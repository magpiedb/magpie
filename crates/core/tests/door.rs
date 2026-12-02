//! JSON TEXT of a caller (ANU-79): the reader of `serde_json` calls itself for each level of a text, up to 128, and
//! 127 levels of `not` of a trace filter needed more than 2 MiB of stack in a debug build (F62). The server and the
//! packages read a text on the thread that has the request or the call: a tokio thread of 2 MiB stopped the server
//! and the Node process (F65). `internals::read_json` counts the levels first, with a loop, and reads a deep text
//! on a thread of its own: here every deep text is read on a caller's thread with a SMALL stack. A stack overflow
//! stops the test process (a signal, no line "FAILED"). Run this file in a debug build too.

use magpiedb::internals::{read_json, SpanDocs};
use magpiedb::*;
use serde_json::{json, Value};

/// Runs `f` on a thread whose stack is `bytes`.
fn on_stack<T: Send>(bytes: usize, f: impl FnOnce() -> T + Send) -> T {
    std::thread::scope(|s| std::thread::Builder::new().stack_size(bytes).spawn_scoped(s, f).unwrap().join().unwrap())
}

fn nest(open: &str, inner: &str, close: &str, n: usize) -> String {
    format!("{}{inner}{}", open.repeat(n), close.repeat(n))
}

/// Texts with `n` levels of each kind of nesting of a filter and of a span, each in the type that reads it, and
/// whether the read of each is the read that `serde_json` makes on a large stack.
fn same_as_the_reader(n: usize) {
    let leaf = r#"{"userId":"u"}"#;
    let lists = nest("[", "0", "]", n);
    let trace = [nest(r#"{"not":"#, leaf, "}", n), nest(r#"{"and":["#, leaf, "]}", n), nest(r#"{"or":["#, leaf, "]}", n), format!(r#"{{"anySpan":[{}]}}"#, nest(r#"{"not":"#, leaf, "}", n))];
    let span = [nest(r#"{"not":"#, leaf, "}", n), nest(r#"{"and":["#, leaf, "]}", n), format!(r#"{{"attributes":{{"k":{lists}}}}}"#)];
    let mut texts: Vec<(&str, String)> = Vec::new();
    for f in &trace {
        texts.push(("TraceQuery", format!(r#"{{"filter":{f}}}"#)));
        texts.push(("DeleteTraces", format!(r#"{{"filter":{f}}}"#)));
    }
    for f in &span {
        texts.push(("SearchQuery", format!(r#"{{"filter":{f}}}"#)));
        texts.push(("Filter", f.clone()));
    }
    texts.push(("spans", format!(r#"[{{"traceId":"t","spanId":"s","kind":"k","startedAt":1,"attributes":{{"k":{lists}}},"events":[{lists}]}}]"#)));
    texts.push(("lists", lists.clone()));
    // What the reader says, on a stack that is large enough for any text (the reader stops at 128 levels).
    fn big<T: serde::de::DeserializeOwned + Send + Sync + std::fmt::Debug>(t: &str) -> Result<String, String> {
        on_stack(64 << 20, || serde_json::from_str::<T>(t).map(|v| format!("{v:?}")).map_err(|e| e.to_string()))
    }
    fn door<T: serde::de::DeserializeOwned + Send + Sync + std::fmt::Debug>(t: &str) -> Result<String, String> {
        // 512 KiB: the 16 levels that are read on the caller's thread fit (`sixteen_levels_need_little_stack`);
        // 127 levels of `not` of a trace filter took more than 512 KiB in a release build and more than 2 MiB in
        // a debug build (F62), so a read of them on this thread stops the process.
        on_stack(512 << 10, || read_json::<T>(t.as_bytes()).map_err(|e| e.to_string())).map(|v| on_stack(64 << 20, || format!("{v:?}")))
    }
    for (ty, t) in texts {
        let (want, got) = match ty {
            "TraceQuery" => (big::<TraceQuery>(&t), door::<TraceQuery>(&t)),
            "DeleteTraces" => (big::<DeleteTraces>(&t), door::<DeleteTraces>(&t)),
            "SearchQuery" => (big::<SearchQuery>(&t), door::<SearchQuery>(&t)),
            "Filter" => (big::<Filter>(&t), door::<Filter>(&t)),
            "spans" => (big::<Vec<Span>>(&t), door::<Vec<Span>>(&t)),
            _ => (big::<Value>(&t), door::<Value>(&t)),
        };
        match (&want, &got) {
            (Ok(a), Ok(b)) => assert!(a == b, "{ty}, {n} levels: another value"),
            // The door says where it stops in its own way; the reason is the reason of the reader.
            (Err(a), Err(b)) if a.contains("recursion limit exceeded") => assert!(b.starts_with("recursion limit exceeded at line 1 column "), "{ty}, {n} levels: {b}"),
            (Err(a), Err(b)) => assert_eq!(a, b, "{ty}, {n} levels"),
            _ => panic!("{ty}, {n} levels: the reader says {want:?}, the door {got:?}"),
        }
    }
}

/// From 1 to 140 levels (the reader reads 127), and far deeper: the door gives what the reader gives, on a
/// caller's stack of 512 KiB.
#[test]
fn a_deep_text_is_read_as_the_reader_reads_it_on_a_small_stack() {
    for n in (1..=140).chain([5_000, 200_000]) {
        same_as_the_reader(n);
    }
}

/// The values of the texts that the door reads on the caller's thread (up to 16 levels) are the values of the
/// reader, and the door says the reader's error at the reader's limit: the 128th level.
#[test]
fn the_door_stops_where_the_reader_stops() {
    let lists = |n: usize| nest("[", "0", "]", n);
    assert!(read_json::<Value>(lists(127).as_bytes()).is_ok());
    let e = read_json::<Value>(lists(128).as_bytes()).unwrap_err().to_string();
    assert_eq!(e, "recursion limit exceeded at line 1 column 128");
    assert!(serde_json::from_str::<Value>(&lists(128)).unwrap_err().to_string().starts_with("recursion limit exceeded"));
    // Brackets in a text in quotes are no levels; an escaped quote does not end the text.
    let quoted = format!(r#"{{"k":"{}\"{}\\","l":[1]}}"#, "[".repeat(300), "{".repeat(300));
    assert_eq!(read_json::<Value>(quoted.as_bytes()).unwrap()["l"], json!([1]));
    // Lines: the column of the line where the 128th level opens.
    let e = read_json::<Value>(format!("[\n  {}", lists(127)).as_bytes()).unwrap_err().to_string();
    assert_eq!(e, "recursion limit exceeded at line 2 column 129");
    // A text that is no JSON is the reader's error.
    assert_eq!(read_json::<Value>(b"[1,").unwrap_err().to_string(), serde_json::from_str::<Value>("[1,").unwrap_err().to_string());
}

/// 16 levels are read on the caller's thread: the most stack per level is `not` of a trace filter. 512 KiB are
/// enough, in both builds.
#[test]
fn sixteen_levels_need_little_stack() {
    let leaf = r#"{"userId":"u"}"#;
    // Each text is 16 levels: the envelope, the nesting, the leaf.
    let texts = [
        format!(r#"{{"filter":{}}}"#, nest(r#"{"not":"#, leaf, "}", 14)),
        format!(r#"{{"filter":{}}}"#, nest(r#"{"and":["#, leaf, "]}", 7)),
        format!(r#"{{"filter":{{"anySpan":[{}]}}}}"#, nest(r#"{"not":"#, leaf, "}", 12)),
    ];
    for t in texts {
        assert_eq!(t.matches(['[', '{']).count(), 16, "{t}");
        assert!(on_stack(512 << 10, || read_json::<TraceQuery>(t.as_bytes()).is_ok()), "{t}");
    }
}

/// The hidden helper of the bench makes the document of a span: the depth rule of a span holds there too, and a
/// very deep span is an error, not a stack overflow.
#[test]
fn span_docs_asks_the_depth_rule() {
    let docs = SpanDocs::new(&internals::store_schema()).unwrap();
    let lists = |n: usize| (0..n).fold(json!(0), |v, _| Value::Array(vec![v]));
    let span = |attributes: Value, events: Option<Value>| Span { attributes: Some(attributes), events, ..Span::new("t", "s", "k", 1) };
    if let Err(e) = docs.doc(span(json!({"k": lists(63)}), Some(lists(64)))) {
        panic!("64 levels: {e}");
    }
    for (what, s) in [("attributes", span(json!({"k": lists(64)}), None)), ("events", span(json!({}), Some(lists(65))))] {
        let e = docs.doc(s).unwrap_err().to_string();
        assert!(e.contains("invalid span") && e.contains("is nested deeper than 64 levels") && e.contains(what), "{what}: {e}");
    }
    // 200,000 levels, on a small stack: the error, and the span is let go level by level.
    // (Not `json!` with the value in it: the macro writes the value with a serializer, which calls itself for each level.)
    let deep = Value::Object([("k".to_string(), lists(200_000))].into_iter().collect());
    let e = on_stack(192 << 10, || docs.doc(span(deep, None)).map(|_| ()).unwrap_err().to_string());
    assert!(e.contains("is nested deeper than 64 levels"), "{e}");
}
