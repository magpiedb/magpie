//! Error messages that never quote a request (ANU-84, D262, D267). The text of a client can be private (a prompt, an
//! email, a name, a key of an attribute, a number), and an answer goes to logs and proxies too: an error gives a fixed
//! reason, a line and column or an index, and the SHA-256 (first 16 hex) and the length of the text it left out. A
//! hash can confirm a guess of the text; it cannot give the text back.
//!
//! Fail closed: a message passes only when its shape is known here. A typed read of JSON (`json`) gives serde's kind
//! and place, and of a message of a `Deserialize` only the known ones. A message of the engine (`error`) is matched
//! against every shape the engine makes (`engine`); a new one gives a fixed reason until it is added here. The
//! server's own messages hold no text of a request (the rule in `crates/server/AGENTS.md`).

use magpiedb::Error;

/// The kind and the place of an error of `serde_json`, without its text.
pub(crate) fn json(e: &serde_json::Error) -> String {
    use serde_json::error::Category;
    let m = e.to_string();
    let place = if e.line() > 0 { format!(" at line {} column {}", e.line(), e.column()) } else { String::new() };
    let kind = match e.classify() {
        // serde_json's own words for a text that is not JSON, and the place: no part of the input.
        Category::Syntax | Category::Eof => return m,
        Category::Io => "the body cannot be read",
        Category::Data if m.starts_with("unknown field") => "an unknown field",
        Category::Data if m.starts_with("unknown variant") => "an unknown name",
        Category::Data if m.starts_with("invalid type") => "a value of the wrong type",
        Category::Data if m.starts_with("invalid value") => "a value that is not allowed",
        Category::Data if m.starts_with("invalid length") => "a list of the wrong length",
        // serde names a missing or a repeated field with the name in the code (a `&'static str`).
        Category::Data if static_field(&m) => return m,
        Category::Data if m == WHICH_TRACES => return m,
        // `json.rs` of the engine: a fixed text and a place.
        Category::Data if m.starts_with("recursion limit exceeded at line ") => return m,
        // A contract read (`contracts.rs`): the path is field names and indexes, the reason is fixed.
        Category::Data if magpiedb::contracts_refusal(&m) => return m,
        // A message of a `Deserialize` of the engine or of this server: only the known ones, without what follows.
        Category::Data => match KNOWN_CUSTOM.iter().find(|k| m.starts_with(**k)) {
            Some(k) => k,
            None if score_object(&m) || otlp_frame(&m) => return m,
            None => "a value that does not fit the request",
        },
    };
    let expected = expected(&m).map_or(String::new(), |x| format!(", expected {x}"));
    format!("{kind}{expected}{place}{}", note(&m))
}

/// The start of a message of a `Deserialize` that is shown (what follows it is not).
const KNOWN_CUSTOM: &[&str] = &[
    "attributes must be an object or an array of [path, value] pairs",
    "scores must be an array of score objects",
    // `SameField` of a step (`steps.rs`): a fixed text, with no path of the request.
    "a same field `attributes.<path>` needs a path of 1 to 256 bytes, with no empty part between dots and no backslash or control character",
];

/// A delete that does not say which traces (D591, `DeleteTraces::read` of the engine): a fixed text, shown whole.
const WHICH_TRACES: &str = "say which traces to delete, with one of the fields userId, sessionId, traceIds or filter: {\"sessionId\": \"chat-1\"}";

/// `score <n>: expected an object` (`api::score_objects`), and serde's place after it.
fn score_object(m: &str) -> bool {
    let place = |s: &str| s.is_empty() || s.strip_prefix(" at line ").is_some_and(|p| p.bytes().all(|b| b.is_ascii_digit() || b == b' ' || b.is_ascii_lowercase()));
    m.strip_prefix("score ")
        .and_then(|r| r.split_once(": expected an object"))
        .is_some_and(|(n, after)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) && place(after))
}

/// An error of the frame of an OTLP/JSON request (`otlp_json.rs`): a fixed text and a position, and serde's place
/// after it: `spans[3] is not an object at line 1 column 80`.
fn otlp_frame(m: &str) -> bool {
    let body = m.split(" at line ").next().unwrap_or(m);
    let item = |list: &str| body.strip_prefix(list).and_then(|r| r.strip_suffix("] is not an object")).is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
    body == "the request is not an object" || ["resourceSpans[", "scopeSpans[", "spans["].into_iter().any(item)
}

/// ``missing field `name` `` or ``duplicate field `name` ``, with a name that a Rust field can have.
fn static_field(m: &str) -> bool {
    let rest = m.strip_prefix("missing field `").or_else(|| m.strip_prefix("duplicate field `"));
    rest.and_then(|r| r.split_once('`')).is_some_and(|(name, after)| {
        !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') && (after.is_empty() || after.starts_with(" at line "))
    })
}

/// What serde expected: the names a field takes (``one of `a`, `b` ``) or a type (`u64`, `a string`). serde writes
/// it after the value, so it is after the LAST `, expected `; it is kept only when it is plain words or a list of
/// names in backquotes. (A value with `, expected ` in it, in a message with no expected part, gives a tail that
/// ends with serde's `` `, there are no fields ``: not a clean list, so it is not kept.)
fn expected(m: &str) -> Option<&str> {
    let tail = &m[m.rfind(", expected ")? + ", expected ".len()..];
    let tail = tail.rsplit_once(" at line ").map_or(tail, |(t, _)| t);
    let words = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b' ');
    let name = |n: &str| n.len() > 2 && n.starts_with('`') && n.ends_with('`') && n[1..n.len() - 1].bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
    let names = tail.strip_prefix("one of ").unwrap_or(tail);
    (words(tail) || names.split(", ").flat_map(|p| p.split(" or ")).all(name)).then_some(tail)
}

/// An error of the engine as a client may see it: a refused query or span by a known shape (`engine`), anything else
/// as it is (those are 5xx, about the server, not about the request).
pub(crate) fn error(e: &Error) -> String {
    match e {
        Error::InvalidQuery(m) => format!("invalid query: {}", engine(m)),
        Error::InvalidSpan(m) => format!("invalid span: {}", engine(m)),
        other => other.to_string(),
    }
}

/// Messages of the engine with no part of a request in them.
const FIXED: &[&str] = &[
    "bucket_ms must be > 0",
    "percentile of errorCount: it is a count of spans, not a value of a span",
    "cursor is not valid: give back the nextCursor of a page unchanged",
    "delete: the id is empty",
    "delete: the filter has no condition, so it matches every trace",
    "delete: inputText and outputText are only for reads. Check the matching traces before deleting by traceIds",
    "aggregate_scores: score.name must be given",
    "score: trace_id and name must not be empty (trace \"\"; a score on a session has a session_id and no trace_id)",
    "cursor is for sort newest, the query has sort oldest",
    "cursor is for sort oldest, the query has sort newest",
    // Run diff (`diff.rs` of the engine, ANU-110): no value of the request in them.
    "diff: a and b must be trace ids (not empty)",
    "diff: trace a not found: no span has its trace id",
    "diff: trace b not found: no span has its trace id",
    "diff: thresholds.durationRatio must be a number of 1 or more",
    "diff: thresholds.tokenRatio must be a number of 1 or more",
    "diff: thresholds.costRatio must be a number of 1 or more",
    "diff: thresholds.cost must be a number of 0 or more",
    // "Why?" (`why.rs` of the engine, ANU-135): no value of the request in them.
    "why: the group a has no condition: give it a filter or traceIds",
    "why: the group b has no condition: give it a filter or traceIds",
    "why: another question of this kind is running, and the time limit ended. Ask again, or with a longer timeLimitMs",
    "why: the time or memory limit ended before the first runs were read. Ask with a longer timeLimitMs, or for groups with smaller runs",
];

/// The starts of messages of the engine that are fixed to their end (only constants of the engine follow).
const FIXED_START: &[&str] = &[
    "the filter is nested deeper than ",
    "delete: the filter is nested deeper than ",
    "text: a phrase with ",
    "text: the pieces of a `contains` or `prefix` text match more than ",
    // The work limit of a text search in packs (`packs/ask.rs` of the engine): two sizes and the advice.
    "text: this search must read ",
    "text: this search read ",
    // Step search (`steps.rs`): two bounds, with only the bound and the advice after them.
    "steps: the steps meet more than ",
    "steps: the check of the steps needs more than ",
    // Run diff: a bound of the engine follows (`MAX_DIFF_STEPS`, `MAX_DIFF_PREVIEW_CHARS`).
    "diff: maxSteps must be from 1 to ",
    "diff: previewChars must be at most ",
    // "Why?": bounds of the engine follow (`MAX_WHY_FACTS`, `MAX_WHY_RUNS`, `MAX_WHY_MS`, `MAX_WHY_IDS`).
    "why: limit must be ",
    "why: maxRuns must be ",
    "why: timeLimitMs must be ",
    "why: at most ",
];

/// Messages of the engine with a value of the request in them: their start, and the reason given for them.
const CUT: &[(&str, &str)] = &[
    ("percentile p must be from 0 to 100 with at most 4 decimals", "percentile p must be from 0 to 100 with at most 4 decimals"),
    ("thenBy must be a field or an attribute", "thenBy must be a field or an attribute"),
    ("thenBy must be a trace field or a root attribute", "thenBy must be a trace field or a root attribute"),
    ("thenBy needs a time bucket in groupBy", "thenBy needs a time bucket in groupBy"),
    ("sort by ", "sort by a value that the query does not ask for (metrics or percentiles)"),
    ("a sum in group ", "a sum in a group does not fit in 64 bits"),
    ("the sum of the values in group ", "the sum of the values in a group does not fit a number"),
    ("cursor is from the list of ", "the cursor is of another list"),
    ("a batch of ", "a batch is too large for one record of the write log: write it in parts"),
    ("score: trace_id and name must not be empty (trace ", "score: trace_id and name must not be empty"),
    // Step search (`steps.rs` of the engine): a name of a step and the counts of the request or of its matches are
    // cut. The bounds are those of `StepLimits::DEFAULT` and `MAX_STEPS` (test `step_messages_name_the_bounds_of_the_engine`).
    ("steps: at most ", "steps: at most 16 steps"),
    ("steps: a step has both `none` and `count`", "steps: a step has both `none` and `count`: write `none: true` or `count: {\"max\": 0}`, not both"),
    ("steps: a relation names no step above it", "steps: a relation names no step above it (a step can name only a step above it in the list, by its `as`)"),
    ("steps: a relation names a step with `count` or `none`", "steps: a relation names a step with `count` or `none`, which takes no one span to compare with"),
    ("steps: `same` needs a step to compare with", "steps: `same` needs a step to compare with: give the step a relation (after, childOf, ...) or put it below a step without `count` or `none`"),
    ("steps: a name (`as`) must not be empty", "steps: a name (`as`) must not be empty"),
    ("steps: two steps have one name (`as`)", "steps: two steps have one name (`as`)"),
    ("steps: more than ", STEP_TRACES),
    ("steps: a tree relation ", STEP_TREE),
    ("steps: a same field `attributes.<path>`", "steps: a same field `attributes.<path>` needs a path of 1 to 256 bytes, with no empty part between dots and no backslash or control character"),
];

/// How to narrow a step query that is over a bound (the words of the engine, `steps.rs` `NARROW`).
macro_rules! step_narrow {
    () => {
        "Narrow the query: a time range (filter.from, filter.to), a user or a name in the filter, or a step that fewer spans meet"
    };
}
const STEP_TRACES: &str = concat!("steps: more than 50000 traces meet the other conditions and the span conditions of the steps, and each must be checked. ", step_narrow!());
const STEP_TREE: &str = concat!("steps: a tree relation (childOf, parentOf, descendantOf, ancestorOf) reads the parent of every span of the traces to check, and they have more than 200000 spans. ", step_narrow!());
/// Fixed messages of `anyOf`. The bounds are `MAX_BRANCHES` and `MAX_BRANCH_STEPS`.
const STEP_ANY: &[&str] = &[
    "steps: give `steps` or `anyOf`, not both",
    "steps: anyOf needs 1 to 8 branches",
    "steps: a branch of anyOf needs at least one step",
    "steps: anyOf has at most 64 steps in all its branches",
];

/// The rules of a span (`Span::rules`, `check_depth`, `check_ids`): the rule, then ` (trace "..", span "..")`.
const SPAN_RULES: &[&str] = &[
    "trace_id, span_id and kind must not be empty",
    "ended_at is before started_at",
    "input_tokens + output_tokens does not fit in 64 bits",
    "cache_read_tokens + cache_write_tokens is more than input_tokens",
    "reasoning_tokens is more than output_tokens",
    "cost must be a number from 0 to 1.8e10",
    "input_cost must be a number from 0 to 1.8e10",
    "output_cost must be a number from 0 to 1.8e10",
    "attributes must be a JSON object",
    "events must be a JSON array",
    "attributes is nested deeper than ",
    "events is nested deeper than ",
    "trace_id is longer than ",
    "span_id is longer than ",
];

/// The rules of a score (`Score::normalized`, `check_key`): `score "<name>" on trace|session "<id>": ` and the rule.
const SCORE_RULES: &[&str] = &[
    "ids, name, source, author and eval id must not contain U+001F",
    "a score is on a trace or on a session, not on both",
    "a score on a session has no span_id",
    "name must not be empty",
    "value must be a finite number (only a category, a score with a label, may have no value)",
    "a boolean score is 0 or 1",
    "a category score needs a label",
    "ids, name, source, author and eval id are longer than 65530 bytes together",
];

/// A message of `Error::InvalidQuery` or `Error::InvalidSpan` by its known shape; any other: a fixed reason.
fn engine(m: &str) -> String {
    if FIXED.contains(&m) || STEP_ANY.contains(&m) || FIXED_START.iter().any(|s| m.starts_with(s)) || magpiedb::contracts_refusal(m) {
        return m.to_string();
    }
    let shown = if let Some((_, reason)) = CUT.iter().find(|(start, _)| m.starts_with(start)) {
        Some((*reason).to_string())
    } else if let Some((head, _)) = m.strip_prefix("text: a phrase of ").and_then(|r| r.split_once(" (this one has")) {
        Some(format!("text: a phrase of {head}"))
    } else if m.starts_with("text: ") {
        Some("text: the search could not be built".into())
    } else if m.starts_with("text ") && m.ends_with(" has no searchable words") {
        Some("text has no searchable words".into())
    } else if m.starts_with("attribute ") && m.contains(": unsupported number") {
        Some("attribute: unsupported number".into())
    } else if m.starts_with("attribute ") && m.contains(": value must be a string, number or boolean") {
        Some("attribute: value must be a string, number or boolean".into())
    } else if let Some(head) = m.split_once(" (trace \"").map(|(h, _)| h).filter(|h| SPAN_RULES.iter().any(|r| h.starts_with(r)) && !h.contains('"')) {
        Some(head.to_string())
    } else if m.starts_with("score ") {
        SCORE_RULES.iter().find(|r| m.ends_with(&format!(": {r}"))).map(|r| format!("score: {r}"))
    } else {
        None
    };
    format!("{}{}", shown.as_deref().unwrap_or("refused (a reason that is not shown)"), note(m))
}

/// The hash and the length of a text that was left out of a message.
fn note(cut: &str) -> String {
    format!(" (detail sha256={}, {} bytes)", &crate::auth::sha256_hex(cut)[..16], cut.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn engine_messages_by_their_shape() {
        let q = |m: &str| error(&Error::InvalidQuery(m.into()));
        assert_eq!(q("bucket_ms must be > 0"), "invalid query: bucket_ms must be > 0");
        let out = q(r#"text "secret" has no searchable words"#);
        assert!(out.starts_with("invalid query: text has no searchable words (detail sha256=") && !out.contains("secret"), "{out}");
        let out = q("cursor is from the list of secret@example.test, not of spans");
        assert!(out.starts_with("invalid query: the cursor is of another list (detail") && !out.contains("secret"), "{out}");
        let out = q("percentile p must be from 0 to 100 with at most 4 decimals, got 987654");
        assert!(!out.contains("987654"), "{out}");
        let s = |m: &str| error(&Error::InvalidSpan(m.into()));
        let out = s(r#"ended_at is before started_at (trace "secret", span "s")"#);
        assert!(out.starts_with("invalid span: ended_at is before started_at (detail") && !out.contains("secret"), "{out}");
        let out = error(&magpiedb::Span::new("secret", "s".repeat(65_531), "k", 1).validate().unwrap_err());
        assert!(out.starts_with("invalid span: span_id is longer than 65530 bytes (detail") && !out.contains("secret"), "{out}");
        let out = s(r#"score "secret" on trace "t": a boolean score is 0 or 1"#);
        assert!(out.starts_with("invalid span: score: a boolean score is 0 or 1 (detail") && !out.contains("secret"), "{out}");
        let long = magpiedb::Score::new("secret", "s".repeat(65_531), 1.0, 1);
        let out = error(&magpiedb::internals::check_score_key(&long).unwrap_err());
        assert!(out.starts_with("invalid span: score: ids, name, source, author and eval id are longer than 65530 bytes together (detail") && !out.contains("secret"), "{out}");
        // A shape that is not known: a fixed reason, never the message.
        let out = q("a new message with 987654 in it");
        assert!(out.starts_with("invalid query: refused (a reason that is not shown) (detail") && !out.contains("987654"), "{out}");
    }

    /// The bounds that the cut messages of step search name are the engine's own.
    #[test]
    fn step_messages_name_the_bounds_of_the_engine() {
        let lim = magpiedb::internals::StepLimits::DEFAULT;
        let at_most = CUT.iter().find(|(s, _)| *s == "steps: at most ").unwrap().1;
        assert_eq!(at_most, format!("steps: at most {} steps", magpiedb::MAX_STEPS));
        assert!(STEP_TRACES.starts_with(&format!("steps: more than {} traces ", lim.traces)) && STEP_TRACES.ends_with(step_narrow!()));
        assert!(STEP_TREE.contains(&format!(" more than {} spans. ", lim.tree_spans)) && STEP_TREE.ends_with(step_narrow!()));
        assert_eq!(STEP_ANY[1], format!("steps: anyOf needs 1 to {} branches", magpiedb::MAX_BRANCHES));
        assert_eq!(STEP_ANY[3], format!("steps: anyOf has at most {} steps in all its branches", magpiedb::MAX_BRANCH_STEPS));
        let q = |m: &str| error(&Error::InvalidQuery(m.into()));
        let out = q("steps: two steps have one name (`as`): \"secret\"");
        assert!(out.starts_with("invalid query: steps: two steps have one name (`as`) (detail") && !out.contains("secret"), "{out}");
        let out = q(&format!("steps: more than {} traces meet the other conditions and the span conditions of the steps (987654), and each must be checked. {}", lim.traces, step_narrow!()));
        assert!(out.starts_with(&format!("invalid query: {STEP_TRACES} (detail")) && !out.contains("987654"), "{out}");
    }

    /// Every refusal of a run diff is shown whole: it holds no value of the request (the engine's own words and
    /// bounds), and a client needs it to fix the call.
    #[test]
    fn diff_messages_are_shown_whole() {
        let q = |m: &str| error(&Error::InvalidQuery(m.into()));
        let messages = [
            format!("diff: maxSteps must be from 1 to {}", magpiedb::MAX_DIFF_STEPS),
            format!("diff: previewChars must be at most {}", magpiedb::MAX_DIFF_PREVIEW_CHARS),
        ];
        for m in FIXED.iter().filter(|m| m.starts_with("diff: ")).map(|m| m.to_string()).chain(messages) {
            assert_eq!(q(&m), format!("invalid query: {m}"));
        }
        assert_eq!(FIXED.iter().filter(|m| m.starts_with("diff: ")).count(), 7);
    }

    /// Every refusal of a "why?" question is shown whole, as the engine writes it.
    #[test]
    fn why_messages_are_shown_whole() {
        let q = |m: &str| error(&Error::InvalidQuery(m.into()));
        let dir = tempfile::tempdir().unwrap();
        let st = magpiedb::Store::open(dir.path(), magpiedb::Options::default()).unwrap();
        for body in [
            r#"{"a": {}}"#.to_string(),
            r#"{"a": {"traceIds": ["x"]}, "b": {}}"#.into(),
            r#"{"a": {"traceIds": ["x"]}, "limit": 0}"#.into(),
            r#"{"a": {"traceIds": ["x"]}, "maxRuns": 1}"#.into(),
            r#"{"a": {"traceIds": ["x"]}, "timeLimitMs": 1}"#.into(),
            serde_json::json!({"a": {"traceIds": vec!["x"; magpiedb::MAX_WHY_IDS + 1]}}).to_string(),
        ] {
            let Err(e @ Error::InvalidQuery(_)) = st.why_traces(&serde_json::from_str(&body).unwrap()) else { panic!("{body:.60}") };
            assert_eq!(error(&e), e.to_string(), "{body:.60}");
            assert!(error(&e).starts_with("invalid query: why: ") && !error(&e).contains("sha256"), "{}", error(&e));
        }
        for m in FIXED.iter().filter(|m| m.starts_with("why: ")) {
            assert_eq!(q(m), format!("invalid query: {m}"));
        }
    }

    #[test]
    fn json_keeps_the_kind_and_the_place_only() {
        #[derive(serde::Deserialize, Debug)]
        #[serde(deny_unknown_fields)]
        #[allow(dead_code)]
        struct T {
            a: u64,
        }
        let e = |text: &str| json(&serde_json::from_str::<T>(text).unwrap_err());
        let m = e(r#"{"a": "secret"}"#);
        assert!(m.starts_with("a value of the wrong type, expected u64 at line 1 column 14 (detail sha256=") && !m.contains("secret"), "{m}");
        let m = e(r#"{"secret`, expected": 1}"#);
        assert!(m.starts_with("an unknown field, expected `a` at line 1") && !m.contains("secret"), "{m}");
        // No expected part in serde's message: a value that brings its own is not kept.
        #[derive(serde::Deserialize, Debug)]
        #[serde(deny_unknown_fields)]
        struct Empty {}
        let m = json(&serde_json::from_str::<Empty>(r#"{"x, expected `secret`": 1}"#).unwrap_err());
        assert!(m.starts_with("an unknown field at line 1") && !m.contains("secret"), "{m}");
        assert_eq!(e("{}"), "missing field `a` at line 1 column 2");
        assert_eq!(e(r#"{"a": 1, "a": 2}"#), "duplicate field `a` at line 1 column 12");
        assert_eq!(e("{"), "EOF while parsing an object at line 1 column 1");
        // A message of a `Deserialize`: only the known start, not what follows.
        let m = json(&magpiedb::internals::read_json::<magpiedb::Filter>(br#"{"attributes": 987654321}"#).unwrap_err());
        assert!(m.starts_with("attributes must be an object or an array of [path, value] pairs at line 1") && !m.contains("987654321"), "{m}");
    }
}
