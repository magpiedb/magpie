//! OTLP/JSON: an export request read straight into the protobuf types, with one odd value touching only its own
//! span (D-ur-1 to D-ur-3, user review F1).
//!
//! Before, the request was read with the serde code of `opentelemetry-proto`, and any value it did not take (an id
//! that is not hex, a time above 2^64, `"doubleValue": "NaN"`) failed the WHOLE request: a `400`, which OTLP clients
//! do not send again, so the good spans of the batch were lost too. Here every value that a span carries is read
//! first as whatever JSON it is (`Loose`), and only then judged for its field: a wrong one refuses its span (the
//! answer names the span by its number and the field by its path, never the value: D262), and the other spans are
//! stored. What is still an error of the whole request: a text that is not JSON, and a request whose frame is not
//! OTLP (`resourceSpans`, `scopeSpans` or `spans` that is not a list): then no span can be counted.
//!
//! The rules per value (the proto3 JSON mapping, protobuf.dev/programming-guides/json, which OTLP/JSON follows with
//! two changes: ids are hex, and enums are numbers):
//! - A lone half of a UTF-16 surrogate pair (`"\ud83d"`, a text cut inside an emoji): U+FFFD, counted
//!   (`Read::replaced`). That is done for every JSON text of a caller, in the engine (`internals::read_json_counted`).
//! - `doubleValue`: a number, or a text: `"NaN"`, `"Infinity"`, `"-Infinity"`, or a number written as a text.
//!   Stored as a span over protobuf is stored (`genai::json_value`: a NaN is the text `"NaN"`).
//! - `intValue`: a whole number of 64 bits, as a number or a decimal text. `bytesValue`: base64 (standard or URL
//!   alphabet, `=` optional). `boolValue`: `true` or `false`. `stringValue`: a text.
//! - `traceId`, `spanId`, `parentSpanId`: hex (an empty text or `null` is no id; `genai::map` judges the length).
//! - `startTimeUnixNano`, `endTimeUnixNano`, `timeUnixNano`: a whole number from 0 to 2^64-1, as a number or a
//!   decimal text.
//! - `kind`, `status.code`: a number, or the name of the value (`"SPAN_KIND_CLIENT"`, `"STATUS_CODE_ERROR"`).
//! - `null` is the default of any field (proto3 JSON). An unknown key is passed over (OTLP/JSON asks it). Fields that
//!   the mapping does not use are passed over unread: `traceState`, `flags`, the `dropped...Count`s, `links`,
//!   `entityRefs`, `schemaUrl`, the attributes of a scope.
//!
//! A value of a resource or of a scope that is wrong refuses every span of that resource or scope.
//!
//! Memory (D272, D276): this reader makes what the old one made, the protobuf types, and no `flatten` buffer
//! around an `AnyValue` (the old reader copied each `AnyValue` into serde's `Content` first). `budget::otlp_json`
//! still counts that copy, so the count stays above this reader (`tests/budget_alloc.rs` measures it).

use std::fmt;
use std::marker::PhantomData;
use std::sync::Arc;

use opentelemetry_proto::tonic::collector::logs::v1::ExportLogsServiceRequest;
use opentelemetry_proto::tonic::collector::trace::v1::ExportTraceServiceRequest;
use opentelemetry_proto::tonic::common::v1::{any_value::Value as Av, AnyValue, ArrayValue, InstrumentationScope, KeyValue, KeyValueList};
use opentelemetry_proto::tonic::logs::v1::{LogRecord, ResourceLogs, ScopeLogs};
use opentelemetry_proto::tonic::resource::v1::Resource;
use opentelemetry_proto::tonic::trace::v1::span::Event;
use opentelemetry_proto::tonic::trace::v1::{ResourceSpans, ScopeSpans, Span, Status};
use serde::de::{self, Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde::Deserialize;

/// What one OTLP/JSON request gives.
#[derive(Debug, Default)]
pub struct Read {
    /// The request, with the spans that are not refused here. (A refused span takes no `Span`: the memory of the
    /// read stays under what `budget::otlp_json` counts for the request.)
    pub req: ExportTraceServiceRequest,
    /// The spans that are refused here, in the order of their numbers: `genai::spans_with` puts them at their places
    /// among the others.
    pub refused: Vec<Refusal>,
    /// Lone halves of UTF-16 surrogate pairs that were read as U+FFFD.
    pub replaced: u64,
}

/// Spans that the reader refuses for one reason: `count` spans from number `first` in the request (from 0, over all
/// resources and scopes, as `genai::spans` counts), and why (the path of the field and what is wrong with it). A
/// wrong value of a resource or a scope refuses all of its spans with ONE reason, kept once (review of the branch,
/// m1: a copy per span took 191 MB for a body of 300 KB with a deep wrong value, while the count was 60 MB).
#[derive(Clone, Debug)]
pub struct Refusal {
    pub first: usize,
    pub count: usize,
    pub why: Arc<str>,
}

/// Reads an OTLP/JSON request (module doc). Err: not JSON, or not the frame of an OTLP request.
pub fn read(body: &[u8]) -> serde_json::Result<Read> {
    let (Request(resource_spans), replaced) = magpiedb::internals::read_json_counted::<Request>(body)?;
    let mut read = Read { replaced, ..Read::default() };
    let mut n = 0usize; // the number in the request of the first span of the scope
    for rs in resource_spans {
        let mut scope_spans = Vec::with_capacity(rs.scope_spans.len());
        for ss in rs.scope_spans {
            let Spans { ok, bad, total } = ss.spans;
            let around = match (&rs.resource, &ss.scope) {
                (Err(b), _) => Some(b.clone().at("resource")),
                (_, Err(b)) => Some(b.clone().at("scope")),
                _ => None,
            };
            match around {
                // A wrong value of the resource or the scope: every span of the scope is refused.
                Some(b) => {
                    drop(ok);
                    if total > 0 {
                        read.refused.push(Refusal { first: n, count: total, why: b.text().into() });
                    }
                }
                None => {
                    read.refused.extend(bad.into_iter().map(|(i, b)| Refusal { first: n + i, count: 1, why: b.text().into() }));
                    scope_spans.push(ScopeSpans { scope: ss.scope.unwrap_or_default(), spans: ok, ..Default::default() });
                }
            }
            n += total;
        }
        read.req.resource_spans.push(ResourceSpans { resource: rs.resource.unwrap_or_default(), scope_spans, ..Default::default() });
    }
    Ok(read)
}

/// What is wrong with a value, and where: a path of fields from the value that is refused (`attributes[2].value.
/// doubleValue`). The path holds field names and positions only, never a key or a value of the client (D262).
#[derive(Clone, Debug)]
struct Bad {
    path: String,
    why: &'static str,
}

impl Bad {
    fn new(why: &'static str) -> Bad {
        Bad { path: String::new(), why }
    }

    /// The same problem, one level out: `place` is the field (or `[i]`, the item of a list) that holds it.
    fn at(mut self, place: &str) -> Bad {
        self.path = match (self.path.is_empty(), self.path.starts_with('[')) {
            (true, _) => place.to_owned(),
            (false, true) => format!("{place}{}", self.path),
            (false, false) => format!("{place}.{}", self.path),
        };
        self
    }

    fn text(&self) -> String {
        format!("{} {}", self.path, self.why)
    }
}

const NOT_OBJECT: &str = "is not an object";
const NOT_LIST: &str = "is not a list";
const NOT_TEXT: &str = "is not a text";
const NOT_HEX: &str = "is not hex (OTLP/JSON writes ids as hex, not as base64)";
const NOT_NANOS: &str = "is not a whole number of nanoseconds from 0 to 2^64-1 (a number or a decimal text)";
const NOT_INT: &str = "is not a whole number of 64 bits (a number or a decimal text)";
const NOT_DOUBLE: &str = "is not a number (or the text \"NaN\", \"Infinity\" or \"-Infinity\")";
const NOT_BOOL: &str = "is not true or false";
const NOT_BASE64: &str = "is not base64";
const NOT_ENUM: &str = "is not a number or a name of its values";

/// A JSON value of a field that holds one value, read as whatever it is; the field judges it after.
#[derive(Debug, Default)]
enum Loose {
    /// No field, or `null`: the default of the field (proto3 JSON).
    #[default]
    Null,
    Bool(bool),
    Int(i64),
    UInt(u64),
    Float(f64),
    Text(String),
    /// An object or a list.
    Other,
}

impl<'de> Deserialize<'de> for Loose {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Loose, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Loose;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("any JSON value")
            }
            fn visit_bool<E>(self, v: bool) -> Result<Loose, E> {
                Ok(Loose::Bool(v))
            }
            fn visit_i64<E>(self, v: i64) -> Result<Loose, E> {
                Ok(Loose::Int(v))
            }
            fn visit_u64<E>(self, v: u64) -> Result<Loose, E> {
                Ok(Loose::UInt(v))
            }
            fn visit_f64<E>(self, v: f64) -> Result<Loose, E> {
                Ok(Loose::Float(v))
            }
            fn visit_str<E>(self, v: &str) -> Result<Loose, E> {
                Ok(Loose::Text(v.to_owned()))
            }
            fn visit_string<E>(self, v: String) -> Result<Loose, E> {
                Ok(Loose::Text(v))
            }
            fn visit_unit<E>(self) -> Result<Loose, E> {
                Ok(Loose::Null)
            }
            fn visit_none<E>(self) -> Result<Loose, E> {
                Ok(Loose::Null)
            }
            fn visit_some<D: Deserializer<'de>>(self, d: D) -> Result<Loose, D::Error> {
                Loose::deserialize(d)
            }
            fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> Result<Loose, A::Error> {
                drain_seq(seq).map(|()| Loose::Other)
            }
            fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Loose, A::Error> {
                drain_map(map).map(|()| Loose::Other)
            }
        }
        d.deserialize_any(V)
    }
}

fn drain_seq<'de, A: SeqAccess<'de>>(mut seq: A) -> Result<(), A::Error> {
    while seq.next_element::<IgnoredAny>()?.is_some() {}
    Ok(())
}

fn drain_map<'de, A: MapAccess<'de>>(mut map: A) -> Result<(), A::Error> {
    while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
    Ok(())
}

impl Loose {
    fn text(self) -> Result<String, &'static str> {
        match self {
            Loose::Null => Ok(String::new()),
            Loose::Text(s) => Ok(s),
            _ => Err(NOT_TEXT),
        }
    }

    fn hex(self) -> Result<Vec<u8>, &'static str> {
        let s = match self {
            Loose::Null => return Ok(Vec::new()),
            Loose::Text(s) => s,
            _ => return Err(NOT_HEX),
        };
        let digit = |c: u8| (c as char).to_digit(16).map(|d| d as u8);
        if s.len() % 2 != 0 {
            return Err(NOT_HEX);
        }
        s.as_bytes().chunks(2).map(|p| Some(digit(p[0])? << 4 | digit(p[1])?)).collect::<Option<Vec<u8>>>().ok_or(NOT_HEX)
    }

    fn nanos(self) -> Result<u64, &'static str> {
        match self {
            Loose::Null => Ok(0),
            Loose::UInt(n) => Ok(n),
            Loose::Int(n) => u64::try_from(n).map_err(|_| NOT_NANOS),
            Loose::Text(s) if !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit()) => s.parse().map_err(|_| NOT_NANOS),
            _ => Err(NOT_NANOS),
        }
    }

    fn int(self) -> Result<i64, &'static str> {
        match self {
            Loose::Int(n) => Ok(n),
            Loose::UInt(n) => i64::try_from(n).map_err(|_| NOT_INT),
            // A number with a point or an exponent that is whole: some encoders write 7.0.
            Loose::Float(f) if f.fract() == 0.0 && (-9.2e18..9.2e18).contains(&f) => Ok(f as i64),
            Loose::Text(s) if !s.is_empty() && s.trim_start_matches('-').bytes().all(|c| c.is_ascii_digit()) => s.parse().map_err(|_| NOT_INT),
            _ => Err(NOT_INT),
        }
    }

    fn double(self) -> Result<f64, &'static str> {
        match self {
            Loose::Float(f) => Ok(f),
            Loose::Int(n) => Ok(n as f64),
            Loose::UInt(n) => Ok(n as f64),
            Loose::Text(s) => match s.as_str() {
                "NaN" => Ok(f64::NAN),
                "Infinity" => Ok(f64::INFINITY),
                "-Infinity" => Ok(f64::NEG_INFINITY),
                // A number as a text. Rust also reads "inf" and "nan": only the characters of a JSON number pass.
                t if !t.is_empty() && t.bytes().all(|c| matches!(c, b'0'..=b'9' | b'-' | b'+' | b'.' | b'e' | b'E')) => {
                    t.parse::<f64>().ok().filter(|f| f.is_finite()).ok_or(NOT_DOUBLE)
                }
                _ => Err(NOT_DOUBLE),
            },
            _ => Err(NOT_DOUBLE),
        }
    }

    fn boolean(self) -> Result<bool, &'static str> {
        match self {
            Loose::Bool(b) => Ok(b),
            _ => Err(NOT_BOOL),
        }
    }

    fn bytes(self) -> Result<Vec<u8>, &'static str> {
        match self {
            Loose::Text(s) => base64(&s).ok_or(NOT_BASE64),
            _ => Err(NOT_BASE64),
        }
    }

    /// An enum: its number, or the name of a value (`names[i]` is value `i`). `null` is 0.
    fn enumerated(self, names: &[&str]) -> Result<i32, &'static str> {
        match self {
            Loose::Null => Ok(0),
            Loose::Int(n) => i32::try_from(n).map_err(|_| NOT_ENUM),
            Loose::UInt(n) => i32::try_from(n).map_err(|_| NOT_ENUM),
            Loose::Text(s) => names.iter().position(|n| *n == s).map(|i| i as i32).ok_or(NOT_ENUM),
            _ => Err(NOT_ENUM),
        }
    }
}

/// Base64 as proto3 JSON reads it: the standard or the URL alphabet, with or without `=` at the end.
fn base64(s: &str) -> Option<Vec<u8>> {
    let body = s.trim_end_matches('=');
    let pad = s.len() - body.len();
    if pad > 2 || (pad > 0 && s.len() % 4 != 0) || body.len() % 4 == 1 {
        return None;
    }
    let mut out = Vec::with_capacity(body.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0u32);
    for c in body.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => return None,
        };
        acc = (acc << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

/// An OTLP object, read field by field into a builder (`Self`), then judged as a whole (`done`).
trait Obj: Default {
    type Out;
    /// The keys it reads, in the camelCase of OTLP/JSON. Any other key is passed over.
    const FIELDS: &'static [&'static str];
    /// Reads the value of `FIELDS[i]` from `map`.
    fn field<'de, A: MapAccess<'de>>(&mut self, i: usize, map: &mut A) -> Result<(), A::Error>;
    /// The value, or the first thing that is wrong in it (the fields in the order of `FIELDS`).
    fn done(self) -> Result<Self::Out, Bad>;
}

/// An object read with `X`: `Ok(None)` for `null`; `Err` for a value that is wrong inside, or that is no object.
struct One<X: Obj>(Result<Option<X::Out>, Bad>);

impl<'de, X: Obj> Deserialize<'de> for One<X> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<One<X>, D::Error> {
        d.deserialize_any(ObjVisitor::<X>(PhantomData))
    }
}

struct ObjVisitor<X>(PhantomData<X>);

impl<'de, X: Obj> Visitor<'de> for ObjVisitor<X> {
    type Value = One<X>;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("an OTLP object")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<One<X>, A::Error> {
        let mut x = X::default();
        while let Some(key) = map.next_key_seed(KeySeed(X::FIELDS))? {
            match key {
                Some(i) => x.field(i, &mut map)?,
                None => drop(map.next_value::<IgnoredAny>()?),
            }
        }
        Ok(One(x.done().map(Some)))
    }
    fn visit_unit<E>(self) -> Result<One<X>, E> {
        Ok(One(Ok(None)))
    }
    fn visit_none<E>(self) -> Result<One<X>, E> {
        Ok(One(Ok(None)))
    }
    fn visit_some<D: Deserializer<'de>>(self, d: D) -> Result<One<X>, D::Error> {
        d.deserialize_any(self)
    }
    fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> Result<One<X>, A::Error> {
        drain_seq(seq).map(|()| One(Err(Bad::new(NOT_OBJECT))))
    }
    fn visit_bool<E>(self, _: bool) -> Result<One<X>, E> {
        Ok(One(Err(Bad::new(NOT_OBJECT))))
    }
    fn visit_i64<E>(self, _: i64) -> Result<One<X>, E> {
        Ok(One(Err(Bad::new(NOT_OBJECT))))
    }
    fn visit_u64<E>(self, _: u64) -> Result<One<X>, E> {
        Ok(One(Err(Bad::new(NOT_OBJECT))))
    }
    fn visit_f64<E>(self, _: f64) -> Result<One<X>, E> {
        Ok(One(Err(Bad::new(NOT_OBJECT))))
    }
    fn visit_str<E>(self, _: &str) -> Result<One<X>, E> {
        Ok(One(Err(Bad::new(NOT_OBJECT))))
    }
}

/// A key of an object: its place in `FIELDS`, with no copy of the key.
struct KeySeed(&'static [&'static str]);

impl<'de> de::DeserializeSeed<'de> for KeySeed {
    type Value = Option<usize>;
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<Option<usize>, D::Error> {
        d.deserialize_str(self)
    }
}

impl<'de> Visitor<'de> for KeySeed {
    type Value = Option<usize>;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("a key")
    }
    fn visit_str<E>(self, v: &str) -> Result<Option<usize>, E> {
        Ok(self.0.iter().position(|f| *f == v))
    }
}

/// A list of values of one kind (attributes, events, the values of an `arrayValue`): the list, or the first item
/// that is wrong (`[i]` and its path). `null` is an empty list; an item that is not an object (`null` too) is wrong.
/// After the first wrong item nothing more is kept.
struct List<X: Obj>(Result<Vec<X::Out>, Bad>);

impl<'de, X: Obj> Deserialize<'de> for List<X> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<List<X>, D::Error> {
        struct V<X>(PhantomData<X>);
        impl<'de, X: Obj> Visitor<'de> for V<X> {
            type Value = List<X>;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("an OTLP list")
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<List<X>, A::Error> {
                let (mut out, mut bad, mut i) = (Vec::new(), None, 0usize);
                while let Some(One(item)) = seq.next_element::<One<X>>()? {
                    // A `null` item is no object either: it would be a value that `budget` does not count.
                    match item.and_then(|v| v.ok_or_else(|| Bad::new(NOT_OBJECT))) {
                        Ok(v) if bad.is_none() => out.push(v),
                        Ok(_) => {}
                        Err(b) => drop(bad.get_or_insert_with(|| b.at(&format!("[{i}]")))),
                    }
                    i += 1;
                }
                Ok(List(bad.map_or(Ok(out), Err)))
            }
            fn visit_unit<E>(self) -> Result<List<X>, E> {
                Ok(List(Ok(Vec::new())))
            }
            fn visit_none<E>(self) -> Result<List<X>, E> {
                Ok(List(Ok(Vec::new())))
            }
            fn visit_some<D: Deserializer<'de>>(self, d: D) -> Result<List<X>, D::Error> {
                d.deserialize_any(self)
            }
            fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<List<X>, A::Error> {
                drain_map(map).map(|()| List(Err(Bad::new(NOT_LIST))))
            }
            fn visit_bool<E>(self, _: bool) -> Result<List<X>, E> {
                Ok(List(Err(Bad::new(NOT_LIST))))
            }
            fn visit_i64<E>(self, _: i64) -> Result<List<X>, E> {
                Ok(List(Err(Bad::new(NOT_LIST))))
            }
            fn visit_u64<E>(self, _: u64) -> Result<List<X>, E> {
                Ok(List(Err(Bad::new(NOT_LIST))))
            }
            fn visit_f64<E>(self, _: f64) -> Result<List<X>, E> {
                Ok(List(Err(Bad::new(NOT_LIST))))
            }
            fn visit_str<E>(self, _: &str) -> Result<List<X>, E> {
                Ok(List(Err(Bad::new(NOT_LIST))))
            }
        }
        d.deserialize_any(V::<X>(PhantomData))
    }
}

/// A list of the frame of the request (`resourceSpans`, `scopeSpans`) or the spans of a scope: `F` decides what an
/// item is. Not a list (and not `null`): an error of the whole request, since no span in it can be counted.
struct Frame<T>(Vec<T>);

/// What one item of a `Frame` becomes.
trait FrameItem<'de>: Sized {
    fn item<A: SeqAccess<'de>>(seq: &mut A, i: usize) -> Result<Option<Self>, A::Error>;
}

impl<'de, T: FrameItem<'de>> Deserialize<'de> for Frame<T> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Frame<T>, D::Error> {
        struct V<T>(PhantomData<T>);
        impl<'de, T: FrameItem<'de>> Visitor<'de> for V<T> {
            type Value = Frame<T>;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a list")
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Frame<T>, A::Error> {
                let mut out = Vec::new();
                while let Some(item) = T::item(&mut seq, out.len())? {
                    out.push(item);
                }
                Ok(Frame(out))
            }
            fn visit_unit<E>(self) -> Result<Frame<T>, E> {
                Ok(Frame(Vec::new()))
            }
            fn visit_none<E>(self) -> Result<Frame<T>, E> {
                Ok(Frame(Vec::new()))
            }
            fn visit_some<D: Deserializer<'de>>(self, d: D) -> Result<Frame<T>, D::Error> {
                d.deserialize_any(self)
            }
        }
        d.deserialize_any(V::<T>(PhantomData))
    }
}

/// An item of `resourceSpans` or `scopeSpans`: an object. Anything else (`null` too, as before) is an error of the
/// request: no client sends it, and `budget::otlp_json` counts only objects there.
struct Part<X: Obj>(X::Out);

impl<'de, X: Obj + Named> FrameItem<'de> for Part<X> {
    fn item<A: SeqAccess<'de>>(seq: &mut A, i: usize) -> Result<Option<Self>, A::Error> {
        match seq.next_element::<One<X>>()? {
            None => Ok(None),
            Some(One(Ok(Some(v)))) => Ok(Some(Part(v))),
            Some(One(Ok(None))) => Err(de::Error::custom(Bad::new(NOT_OBJECT).at(&format!("[{i}]")).at(X::NAME).text())),
            Some(One(Err(bad))) => Err(de::Error::custom(bad.at(&format!("[{i}]")).at(X::NAME).text())),
        }
    }
}

/// The name of the list that holds an object of the frame, for the error of the request.
trait Named {
    const NAME: &'static str;
}

/// The spans of a scope: those that are read (`ok`), and the others with their number in the scope and why. A span
/// that is not an object (`null` too) is an error of the request, as before: it has no field to name, no client
/// sends it, and `budget::otlp_json` counts only objects as spans.
#[derive(Default)]
struct Spans {
    ok: Vec<Span>,
    bad: Vec<(usize, Bad)>,
    total: usize,
}

impl<'de> Deserialize<'de> for Spans {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Spans, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Spans;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a list of spans")
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Spans, A::Error> {
                let mut out = Spans::default();
                while let Some(One(span)) = seq.next_element::<One<SpanB>>()? {
                    match span {
                        Ok(Some(s)) => out.ok.push(s),
                        Err(b) if !b.path.is_empty() => out.bad.push((out.total, b)),
                        Ok(None) | Err(_) => return Err(de::Error::custom(format!("spans[{}] is not an object", out.total))),
                    }
                    out.total += 1;
                }
                Ok(out)
            }
            fn visit_unit<E>(self) -> Result<Spans, E> {
                Ok(Spans::default())
            }
            fn visit_none<E>(self) -> Result<Spans, E> {
                Ok(Spans::default())
            }
            fn visit_some<D: Deserializer<'de>>(self, d: D) -> Result<Spans, D::Error> {
                d.deserialize_any(self)
            }
        }
        d.deserialize_any(V)
    }
}

/// A list of the frame read once in its object: a second copy is serde's "duplicate field" (the words of main's
/// reader; `redact::json` shows them).
fn once<E: de::Error>(seen: &mut bool, key: &'static str) -> Result<(), E> {
    if std::mem::replace(seen, true) {
        return Err(E::duplicate_field(key));
    }
    Ok(())
}

fn judge<T>(value: Loose, field: &str, f: impl FnOnce(Loose) -> Result<T, &'static str>) -> Result<T, Bad> {
    f(value).map_err(|why| Bad::new(why).at(field))
}

fn list<T>(value: Option<Result<Vec<T>, Bad>>, field: &str) -> Result<Vec<T>, Bad> {
    value.unwrap_or(Ok(Vec::new())).map_err(|b| b.at(field))
}

/// `{"resourceSpans": [...]}`.
struct Request(Vec<ResourceSpansOut>);

impl<'de> Deserialize<'de> for Request {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Request, D::Error> {
        match One::<RequestB>::deserialize(d)?.0 {
            Ok(Some(r)) => Ok(Request(r)),
            Ok(None) | Err(_) => Err(de::Error::custom("the request is not an object")),
        }
    }
}

/// The request; the `bool`: `resourceSpans` was read (a second copy of the key is an error of the request, review of
/// the branch, m2: the last list won and the spans of the first were gone with a 200).
#[derive(Default)]
struct RequestB(Vec<ResourceSpansOut>, bool);

impl Obj for RequestB {
    type Out = Vec<ResourceSpansOut>;
    const FIELDS: &'static [&'static str] = &["resourceSpans"];
    fn field<'de, A: MapAccess<'de>>(&mut self, _: usize, map: &mut A) -> Result<(), A::Error> {
        once(&mut self.1, "resourceSpans")?;
        self.0 = map.next_value::<Frame<Part<ResourceSpansB>>>()?.0.into_iter().map(|p| p.0).collect();
        Ok(())
    }
    fn done(self) -> Result<Self::Out, Bad> {
        Ok(self.0)
    }
}

struct ResourceSpansOut {
    resource: Result<Option<Resource>, Bad>,
    scope_spans: Vec<ScopeSpansOut>,
}

impl Default for ResourceSpansOut {
    fn default() -> ResourceSpansOut {
        ResourceSpansOut { resource: Ok(None), scope_spans: Vec::new() }
    }
}

/// A resource span; the `bool`: `scopeSpans` was read.
#[derive(Default)]
struct ResourceSpansB(ResourceSpansOut, bool);

impl Named for ResourceSpansB {
    const NAME: &'static str = "resourceSpans";
}

impl Obj for ResourceSpansB {
    type Out = ResourceSpansOut;
    const FIELDS: &'static [&'static str] = &["resource", "scopeSpans"];
    fn field<'de, A: MapAccess<'de>>(&mut self, i: usize, map: &mut A) -> Result<(), A::Error> {
        match i {
            0 => self.0.resource = map.next_value::<One<ResourceB>>()?.0,
            _ => {
                once(&mut self.1, "scopeSpans")?;
                self.0.scope_spans = map.next_value::<Frame<Part<ScopeSpansB>>>()?.0.into_iter().map(|p| p.0).collect();
            }
        }
        Ok(())
    }
    fn done(self) -> Result<Self::Out, Bad> {
        Ok(self.0)
    }
}

struct ScopeSpansOut {
    scope: Result<Option<InstrumentationScope>, Bad>,
    spans: Spans,
}

impl Default for ScopeSpansOut {
    fn default() -> ScopeSpansOut {
        ScopeSpansOut { scope: Ok(None), spans: Spans::default() }
    }
}

/// A scope span; the `bool`: `spans` was read.
#[derive(Default)]
struct ScopeSpansB(ScopeSpansOut, bool);

impl Named for ScopeSpansB {
    const NAME: &'static str = "scopeSpans";
}

impl Obj for ScopeSpansB {
    type Out = ScopeSpansOut;
    const FIELDS: &'static [&'static str] = &["scope", "spans"];
    fn field<'de, A: MapAccess<'de>>(&mut self, i: usize, map: &mut A) -> Result<(), A::Error> {
        match i {
            0 => self.0.scope = map.next_value::<One<ScopeB>>()?.0,
            _ => {
                once(&mut self.1, "spans")?;
                self.0.spans = map.next_value::<Spans>()?;
            }
        }
        Ok(())
    }
    fn done(self) -> Result<Self::Out, Bad> {
        Ok(self.0)
    }
}

#[derive(Default)]
struct ResourceB {
    attributes: Option<Result<Vec<KeyValue>, Bad>>,
}

impl Obj for ResourceB {
    type Out = Resource;
    const FIELDS: &'static [&'static str] = &["attributes"];
    fn field<'de, A: MapAccess<'de>>(&mut self, _: usize, map: &mut A) -> Result<(), A::Error> {
        self.attributes = Some(map.next_value::<List<KvB>>()?.0);
        Ok(())
    }
    fn done(self) -> Result<Resource, Bad> {
        Ok(Resource { attributes: list(self.attributes, "attributes")?, ..Default::default() })
    }
}

/// The scope: its name and version (the mapping stores no attribute of a scope: they are passed over unread).
#[derive(Default)]
struct ScopeB {
    name: Loose,
    version: Loose,
}

impl Obj for ScopeB {
    type Out = InstrumentationScope;
    const FIELDS: &'static [&'static str] = &["name", "version"];
    fn field<'de, A: MapAccess<'de>>(&mut self, i: usize, map: &mut A) -> Result<(), A::Error> {
        match i {
            0 => self.name = map.next_value()?,
            _ => self.version = map.next_value()?,
        }
        Ok(())
    }
    fn done(self) -> Result<InstrumentationScope, Bad> {
        Ok(InstrumentationScope { name: judge(self.name, "name", Loose::text)?, version: judge(self.version, "version", Loose::text)?, ..Default::default() })
    }
}

const SPAN_KINDS: &[&str] = &["SPAN_KIND_UNSPECIFIED", "SPAN_KIND_INTERNAL", "SPAN_KIND_SERVER", "SPAN_KIND_CLIENT", "SPAN_KIND_PRODUCER", "SPAN_KIND_CONSUMER"];
const STATUS_CODES: &[&str] = &["STATUS_CODE_UNSET", "STATUS_CODE_OK", "STATUS_CODE_ERROR"];

#[derive(Default)]
struct SpanB {
    trace_id: Loose,
    span_id: Loose,
    parent_span_id: Loose,
    name: Loose,
    kind: Loose,
    start: Loose,
    end: Loose,
    attributes: Option<Result<Vec<KeyValue>, Bad>>,
    events: Option<Result<Vec<Event>, Bad>>,
    status: Option<Result<Option<Status>, Bad>>,
}

impl Obj for SpanB {
    type Out = Span;
    const FIELDS: &'static [&'static str] = &["traceId", "spanId", "parentSpanId", "name", "kind", "startTimeUnixNano", "endTimeUnixNano", "attributes", "events", "status"];
    fn field<'de, A: MapAccess<'de>>(&mut self, i: usize, map: &mut A) -> Result<(), A::Error> {
        match i {
            0 => self.trace_id = map.next_value()?,
            1 => self.span_id = map.next_value()?,
            2 => self.parent_span_id = map.next_value()?,
            3 => self.name = map.next_value()?,
            4 => self.kind = map.next_value()?,
            5 => self.start = map.next_value()?,
            6 => self.end = map.next_value()?,
            7 => self.attributes = Some(map.next_value::<List<KvB>>()?.0),
            8 => self.events = Some(map.next_value::<List<EventB>>()?.0),
            _ => self.status = Some(map.next_value::<One<StatusB>>()?.0),
        }
        Ok(())
    }
    fn done(self) -> Result<Span, Bad> {
        Ok(Span {
            trace_id: judge(self.trace_id, "traceId", Loose::hex)?,
            span_id: judge(self.span_id, "spanId", Loose::hex)?,
            parent_span_id: judge(self.parent_span_id, "parentSpanId", Loose::hex)?,
            name: judge(self.name, "name", Loose::text)?,
            kind: judge(self.kind, "kind", |v| v.enumerated(SPAN_KINDS))?,
            start_time_unix_nano: judge(self.start, "startTimeUnixNano", Loose::nanos)?,
            end_time_unix_nano: judge(self.end, "endTimeUnixNano", Loose::nanos)?,
            attributes: list(self.attributes, "attributes")?,
            events: list(self.events, "events")?,
            status: self.status.unwrap_or(Ok(None)).map_err(|b| b.at("status"))?,
            ..Default::default()
        })
    }
}

#[derive(Default)]
struct EventB {
    time: Loose,
    name: Loose,
    attributes: Option<Result<Vec<KeyValue>, Bad>>,
}

impl Obj for EventB {
    type Out = Event;
    const FIELDS: &'static [&'static str] = &["timeUnixNano", "name", "attributes"];
    fn field<'de, A: MapAccess<'de>>(&mut self, i: usize, map: &mut A) -> Result<(), A::Error> {
        match i {
            0 => self.time = map.next_value()?,
            1 => self.name = map.next_value()?,
            _ => self.attributes = Some(map.next_value::<List<KvB>>()?.0),
        }
        Ok(())
    }
    fn done(self) -> Result<Event, Bad> {
        Ok(Event {
            time_unix_nano: judge(self.time, "timeUnixNano", Loose::nanos)?,
            name: judge(self.name, "name", Loose::text)?,
            attributes: list(self.attributes, "attributes")?,
            ..Default::default()
        })
    }
}

#[derive(Default)]
struct StatusB {
    message: Loose,
    code: Loose,
}

impl Obj for StatusB {
    type Out = Status;
    const FIELDS: &'static [&'static str] = &["message", "code"];
    fn field<'de, A: MapAccess<'de>>(&mut self, i: usize, map: &mut A) -> Result<(), A::Error> {
        match i {
            0 => self.message = map.next_value()?,
            _ => self.code = map.next_value()?,
        }
        Ok(())
    }
    fn done(self) -> Result<Status, Bad> {
        Ok(Status { message: judge(self.message, "message", Loose::text)?, code: judge(self.code, "code", |v| v.enumerated(STATUS_CODES))? })
    }
}

#[derive(Default)]
struct KvB {
    key: Loose,
    value: Option<Result<Option<AnyValue>, Bad>>,
}

impl Obj for KvB {
    type Out = KeyValue;
    const FIELDS: &'static [&'static str] = &["key", "value"];
    fn field<'de, A: MapAccess<'de>>(&mut self, i: usize, map: &mut A) -> Result<(), A::Error> {
        match i {
            0 => self.key = map.next_value()?,
            _ => self.value = Some(map.next_value::<One<AnyB>>()?.0),
        }
        Ok(())
    }
    fn done(self) -> Result<KeyValue, Bad> {
        Ok(KeyValue { key: judge(self.key, "key", Loose::text)?, value: self.value.unwrap_or(Ok(None)).map_err(|b| b.at("value"))?, ..Default::default() })
    }
}

/// An `AnyValue`: the last of its value keys that is set wins (as before), and `null` is no value.
#[derive(Default)]
struct AnyB {
    value: Option<Av>,
    bad: Option<Bad>,
}

impl Obj for AnyB {
    type Out = AnyValue;
    const FIELDS: &'static [&'static str] = &["stringValue", "boolValue", "intValue", "doubleValue", "arrayValue", "kvlistValue", "bytesValue"];
    fn field<'de, A: MapAccess<'de>>(&mut self, i: usize, map: &mut A) -> Result<(), A::Error> {
        let got: Result<Option<Av>, Bad> = match i {
            4 => map.next_value::<One<ArrayB>>()?.0.map(|a| a.map(Av::ArrayValue)),
            5 => map.next_value::<One<KvListB>>()?.0.map(|l| l.map(Av::KvlistValue)),
            _ => {
                let v: Loose = map.next_value()?;
                if matches!(v, Loose::Null) {
                    return Ok(());
                }
                match i {
                    0 => v.text().map(Av::StringValue),
                    1 => v.boolean().map(Av::BoolValue),
                    2 => v.int().map(Av::IntValue),
                    3 => v.double().map(Av::DoubleValue),
                    _ => v.bytes().map(Av::BytesValue),
                }
                .map(Some)
                .map_err(Bad::new)
            }
        };
        match got {
            Ok(Some(v)) => self.value = Some(v),
            Ok(None) => {}
            Err(b) => drop(self.bad.get_or_insert_with(|| b.at(Self::FIELDS[i]))),
        }
        Ok(())
    }
    fn done(self) -> Result<AnyValue, Bad> {
        match self.bad {
            Some(b) => Err(b),
            None => Ok(AnyValue { value: self.value }),
        }
    }
}

#[derive(Default)]
struct ArrayB {
    values: Option<Result<Vec<AnyValue>, Bad>>,
}

impl Obj for ArrayB {
    type Out = ArrayValue;
    const FIELDS: &'static [&'static str] = &["values"];
    fn field<'de, A: MapAccess<'de>>(&mut self, _: usize, map: &mut A) -> Result<(), A::Error> {
        self.values = Some(map.next_value::<List<AnyB>>()?.0);
        Ok(())
    }
    fn done(self) -> Result<ArrayValue, Bad> {
        Ok(ArrayValue { values: list(self.values, "values")? })
    }
}

#[derive(Default)]
struct KvListB {
    values: Option<Result<Vec<KeyValue>, Bad>>,
}

impl Obj for KvListB {
    type Out = KeyValueList;
    const FIELDS: &'static [&'static str] = &["values"];
    fn field<'de, A: MapAccess<'de>>(&mut self, _: usize, map: &mut A) -> Result<(), A::Error> {
        self.values = Some(map.next_value::<List<KvB>>()?.0);
        Ok(())
    }
    fn done(self) -> Result<KeyValueList, Bad> {
        Ok(KeyValueList { values: list(self.values, "values")? })
    }
}

// ---- Logs (ANU-97) ----
//
// A logs request is read by the same rules: a value wrong for its field refuses its log record (a wrong value of a
// resource or a scope: every record of it), never the request. Only the fields that the GenAI events use are read
// (`logs.rs`): `timeUnixNano`, `observedTimeUnixNano`, `traceId`, `spanId`, `eventName`, `attributes`, `body`; the
// others are passed over unread. `budget::otlp_json` prices the keys of a logs request as the largest struct.

/// What one OTLP/JSON logs request gives: the request with the records that are read, the count of the records
/// refused here and the first reasons (paths of fields, never values: D262), and the lone surrogate halves read as
/// U+FFFD.
#[derive(Debug, Default)]
pub struct LogsRead {
    pub req: ExportLogsServiceRequest,
    pub refused: u64,
    pub reasons: Vec<String>,
    pub replaced: u64,
}

/// Reads an OTLP/JSON logs request. Err: not JSON, or not the frame of an OTLP logs request.
pub fn read_logs(body: &[u8]) -> serde_json::Result<LogsRead> {
    let (LogsRequest(resource_logs), replaced) = magpiedb::internals::read_json_counted::<LogsRequest>(body)?;
    let mut read = LogsRead { replaced, ..LogsRead::default() };
    let why = |read: &mut LogsRead, n: usize, b: &Bad| {
        read.refused += n as u64;
        if read.reasons.len() < crate::genai::Refused::KEEP {
            read.reasons.push(b.text());
        }
    };
    for rl in resource_logs {
        let mut scope_logs = Vec::with_capacity(rl.scope_logs.len());
        for sl in rl.scope_logs {
            let Records { ok, bad, total } = sl.records;
            match (&rl.resource, &sl.scope) {
                (Err(b), _) => why(&mut read, total, &b.clone().at("resource")),
                (_, Err(b)) => why(&mut read, total, &b.clone().at("scope")),
                _ => {
                    for (_, b) in &bad {
                        why(&mut read, 1, b);
                    }
                    scope_logs.push(ScopeLogs { scope: sl.scope.unwrap_or_default(), log_records: ok, ..Default::default() });
                }
            }
        }
        read.req.resource_logs.push(ResourceLogs { resource: rl.resource.unwrap_or_default(), scope_logs, ..Default::default() });
    }
    Ok(read)
}

/// `{"resourceLogs": [...]}`.
struct LogsRequest(Vec<ResourceLogsOut>);

impl<'de> Deserialize<'de> for LogsRequest {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<LogsRequest, D::Error> {
        match One::<LogsRequestB>::deserialize(d)?.0 {
            Ok(Some(r)) => Ok(LogsRequest(r)),
            Ok(None) | Err(_) => Err(de::Error::custom("the request is not an object")),
        }
    }
}

#[derive(Default)]
struct LogsRequestB(Vec<ResourceLogsOut>, bool);

impl Obj for LogsRequestB {
    type Out = Vec<ResourceLogsOut>;
    const FIELDS: &'static [&'static str] = &["resourceLogs"];
    fn field<'de, A: MapAccess<'de>>(&mut self, _: usize, map: &mut A) -> Result<(), A::Error> {
        once(&mut self.1, "resourceLogs")?;
        self.0 = map.next_value::<Frame<Part<ResourceLogsB>>>()?.0.into_iter().map(|p| p.0).collect();
        Ok(())
    }
    fn done(self) -> Result<Self::Out, Bad> {
        Ok(self.0)
    }
}

struct ResourceLogsOut {
    resource: Result<Option<Resource>, Bad>,
    scope_logs: Vec<ScopeLogsOut>,
}

impl Default for ResourceLogsOut {
    fn default() -> ResourceLogsOut {
        ResourceLogsOut { resource: Ok(None), scope_logs: Vec::new() }
    }
}

#[derive(Default)]
struct ResourceLogsB(ResourceLogsOut, bool);

impl Named for ResourceLogsB {
    const NAME: &'static str = "resourceLogs";
}

impl Obj for ResourceLogsB {
    type Out = ResourceLogsOut;
    const FIELDS: &'static [&'static str] = &["resource", "scopeLogs"];
    fn field<'de, A: MapAccess<'de>>(&mut self, i: usize, map: &mut A) -> Result<(), A::Error> {
        match i {
            0 => self.0.resource = map.next_value::<One<ResourceB>>()?.0,
            _ => {
                once(&mut self.1, "scopeLogs")?;
                self.0.scope_logs = map.next_value::<Frame<Part<ScopeLogsB>>>()?.0.into_iter().map(|p| p.0).collect();
            }
        }
        Ok(())
    }
    fn done(self) -> Result<Self::Out, Bad> {
        Ok(self.0)
    }
}

struct ScopeLogsOut {
    scope: Result<Option<InstrumentationScope>, Bad>,
    records: Records,
}

impl Default for ScopeLogsOut {
    fn default() -> ScopeLogsOut {
        ScopeLogsOut { scope: Ok(None), records: Records::default() }
    }
}

#[derive(Default)]
struct ScopeLogsB(ScopeLogsOut, bool);

impl Named for ScopeLogsB {
    const NAME: &'static str = "scopeLogs";
}

impl Obj for ScopeLogsB {
    type Out = ScopeLogsOut;
    const FIELDS: &'static [&'static str] = &["scope", "logRecords"];
    fn field<'de, A: MapAccess<'de>>(&mut self, i: usize, map: &mut A) -> Result<(), A::Error> {
        match i {
            0 => self.0.scope = map.next_value::<One<ScopeB>>()?.0,
            _ => {
                once(&mut self.1, "logRecords")?;
                self.0.records = map.next_value::<Records>()?;
            }
        }
        Ok(())
    }
    fn done(self) -> Result<Self::Out, Bad> {
        Ok(self.0)
    }
}

/// The log records of a scope, as `Spans`: those read, and the others with their number and why. A record that is
/// not an object is an error of the request.
#[derive(Default)]
struct Records {
    ok: Vec<LogRecord>,
    bad: Vec<(usize, Bad)>,
    total: usize,
}

impl<'de> Deserialize<'de> for Records {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Records, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Records;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a list of log records")
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Records, A::Error> {
                let mut out = Records::default();
                while let Some(One(r)) = seq.next_element::<One<LogRecordB>>()? {
                    match r {
                        Ok(Some(r)) => out.ok.push(r),
                        Err(b) if !b.path.is_empty() => out.bad.push((out.total, b.at(&format!("logRecords[{}]", out.total)))),
                        Ok(None) | Err(_) => return Err(de::Error::custom(format!("logRecords[{}] is not an object", out.total))),
                    }
                    out.total += 1;
                }
                Ok(out)
            }
            fn visit_unit<E>(self) -> Result<Records, E> {
                Ok(Records::default())
            }
            fn visit_none<E>(self) -> Result<Records, E> {
                Ok(Records::default())
            }
            fn visit_some<D: Deserializer<'de>>(self, d: D) -> Result<Records, D::Error> {
                d.deserialize_any(self)
            }
        }
        d.deserialize_any(V)
    }
}

#[derive(Default)]
struct LogRecordB {
    time: Loose,
    observed: Loose,
    trace_id: Loose,
    span_id: Loose,
    event_name: Loose,
    attributes: Option<Result<Vec<KeyValue>, Bad>>,
    body: Option<Result<Option<AnyValue>, Bad>>,
}

impl Obj for LogRecordB {
    type Out = LogRecord;
    const FIELDS: &'static [&'static str] = &["timeUnixNano", "observedTimeUnixNano", "traceId", "spanId", "eventName", "attributes", "body"];
    fn field<'de, A: MapAccess<'de>>(&mut self, i: usize, map: &mut A) -> Result<(), A::Error> {
        match i {
            0 => self.time = map.next_value()?,
            1 => self.observed = map.next_value()?,
            2 => self.trace_id = map.next_value()?,
            3 => self.span_id = map.next_value()?,
            4 => self.event_name = map.next_value()?,
            5 => self.attributes = Some(map.next_value::<List<KvB>>()?.0),
            _ => self.body = Some(map.next_value::<One<AnyB>>()?.0),
        }
        Ok(())
    }
    fn done(self) -> Result<LogRecord, Bad> {
        Ok(LogRecord {
            time_unix_nano: judge(self.time, "timeUnixNano", Loose::nanos)?,
            observed_time_unix_nano: judge(self.observed, "observedTimeUnixNano", Loose::nanos)?,
            trace_id: judge(self.trace_id, "traceId", Loose::hex)?,
            span_id: judge(self.span_id, "spanId", Loose::hex)?,
            event_name: judge(self.event_name, "eventName", Loose::text)?,
            attributes: list(self.attributes, "attributes")?,
            body: self.body.unwrap_or(Ok(None)).map_err(|b| b.at("body"))?,
            ..Default::default()
        })
    }
}
