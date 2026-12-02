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

/// How deep a JSON value of a span may be nested (`attributes`, `events`): a list or an object is one level, and
/// what is in it is one level deeper. A span with a deeper value is refused when it comes in
/// (`Error::InvalidSpan`), before the write log. The limit of a filter is `MAX_FILTER_DEPTH`.
///
/// Why a rule, and why this number: the reader of JSON (`serde_json`) stops at 128 levels, and every place that
/// holds a span puts levels of its own around it (a record of the write log: four around `attributes`; a line of an
/// export; an answer of the server). A span that was just under 128 was accepted, its write was answered, and the
/// store could not read its own log after a crash. 64 is far under every reader, and far over what a trace holds.
///
/// The levels are counted on the value itself, with a loop, before anything that calls itself for each level
/// touches it, and before every other reason to return (a store that is read-only or has failed, a span that is
/// invalid in another way): so a value of any depth that Rust code builds gets an error, not a stack overflow, and
/// a span that the store took over and refuses is let go level by level. A caller that keeps such a value still
/// owns it: its own drop calls itself for each level, and a very deep value must be taken apart by the caller.
pub const MAX_JSON_DEPTH: usize = 64;

/// How deep a filter may be nested, the SAME for a query and for a delete (`query::check_levels`): each `and`,
/// `or`, `not` and each span condition of a trace filter (`root`, `any_span`) is one level deeper than the filter
/// it is in, and a list or an object in a value of `attributes` counts on from there. A deeper filter is refused
/// (`Error::InvalidQuery`).
///
/// Why this number: a delete by filter is a record of the write log, and one level of a filter can be two levels
/// of JSON (an `and` is a list and an object). With 32, no record that the store writes is deeper than 100 levels
/// of JSON (wal.rs, test `no_record_of_this_build_is_deeper_than_100_levels`: the deepest is measured there), far
/// under the 128 where the reader of JSON stops. A filter of a real query has 2 to 5 levels. (With 64, a delete
/// by 64 levels of `and` was a record of 133 levels: the store took the delete and could not read its own log.)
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
/// `INLINE_DEPTH` is read on a thread of its own with `TEXT_STACK`.
pub(crate) fn read<T: serde::de::DeserializeOwned + Send>(text: &[u8]) -> serde_json::Result<T> {
    use serde::de::Error;
    match text_depth(text) {
        (_, Some((line, column))) => Err(serde_json::Error::custom(format!("recursion limit exceeded at line {line} column {column}"))),
        (depth, None) if depth <= INLINE_DEPTH => serde_json::from_slice(text),
        _ => std::thread::scope(|s| match std::thread::Builder::new().name("magpie-json".into()).stack_size(TEXT_STACK).spawn_scoped(s, || serde_json::from_slice(text)) {
            Ok(reader) => reader.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic)),
            Err(e) => Err(serde_json::Error::custom(format!("cannot start a thread to read a JSON text: {e}"))),
        }),
    }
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

/// A JSON text as a `Value`: the whole text must be one value.
pub(crate) fn from_str(text: &str) -> serde_json::Result<Value> {
    let mut de = serde_json::Deserializer::from_str(text);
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

#[cfg(test)]
mod tests {
    use super::*;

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

    /// The tests of this crate run in a build where `serde_json` reads the key in its own way (the feature
    /// `raw_value`, by `[dev-dependencies]`): so they see what `magpie-server` sees. If this fails, the feature is
    /// gone from the test build, and the tests of this file and `json_values_survive_recovery` prove less.
    #[test]
    fn the_tests_run_with_the_feature_that_changes_the_reader() {
        let v: Value = serde_json::from_str(r#"{"$serde_json::private::RawValue":"1"}"#).unwrap();
        assert_eq!(v, Value::from(1), "`serde_json::Value` reads the key as a plain key in this build: is `raw_value` still a dev-dependency feature?");
    }
}
