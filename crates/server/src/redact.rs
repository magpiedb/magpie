//! Error messages that never quote a request (ANU-84, D262). The text of a client can be private (a prompt, an
//! email, a name, a key of an attribute), and an answer goes to logs and proxies too: an error gives a fixed reason,
//! a line and column or an index, and the SHA-256 (first 16 hex) and the length of the text it cut out. A hash can
//! confirm a guess of the text; it cannot give the text back.
//!
//! Two sources. A typed read of JSON (`json`): serde quotes the value it did not take and the key it does not know,
//! and does not escape the quotes of a key, so no word of its message is kept: only its kind and place. Every other
//! message (`scrub`): the engine and this server write a value of the client as `{:?}` (in double quotes) or as JSON;
//! `scrub` takes out what is in quotes, and what follows `got `. Answers of 4xx pass through `scrub` where they are
//! made (`api::ApiError`, `otlp_error`, the gRPC status), so a new message that quotes its value is caught there.

/// The kind and the place of an error of `serde_json`, without its text.
pub(crate) fn json(e: &serde_json::Error) -> String {
    use serde_json::error::Category;
    let m = e.to_string();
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
        // `json.rs` of the engine: a fixed text and a place.
        Category::Data if m.starts_with("recursion limit exceeded") => return m,
        // A message of a `Deserialize` of the engine or of this server: a value in it is in quotes.
        Category::Data => return scrub(&m, true),
    };
    let place = if e.line() > 0 { format!(" at line {} column {}", e.line(), e.column()) } else { String::new() };
    let expected = expected(&m).map_or(String::new(), |x| format!(", expected {x}"));
    format!("{kind}{expected}{place}{}", note(&m))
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

/// ``missing field `name` `` or ``duplicate field `name` ``, with a name that a Rust field can have.
fn static_field(m: &str) -> bool {
    let rest = m.strip_prefix("missing field `").or_else(|| m.strip_prefix("duplicate field `"));
    rest.and_then(|r| r.split_once('`')).is_some_and(|(name, after)| {
        !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') && (after.is_empty() || after.starts_with(" at line "))
    })
}

/// `m` with what is in double quotes (with `\` escapes, as `{:?}` and JSON write them) as `"…"`, what is between
/// the first and the last single quote as `'…'`, with `backquotes` what is in backquotes as `` `…` ``, and what
/// follows `got ` as `…`. When something was cut out: its hash and length at the end.
pub(crate) fn scrub(m: &str, backquotes: bool) -> String {
    let last_single = m.rfind('\'');
    let mut out = String::with_capacity(m.len());
    let mut it = m.char_indices();
    while let Some((i, c)) = it.next() {
        match c {
            '"' => {
                out.push_str("\"…\"");
                while let Some((_, c)) = it.next() {
                    match c {
                        '\\' => {
                            it.next();
                        }
                        '"' => break,
                        _ => {}
                    }
                }
            }
            '`' if backquotes => {
                out.push_str("`…`");
                it.by_ref().find(|(_, c)| *c == '`');
            }
            '\'' if last_single.is_some_and(|l| l > i) => {
                out.push_str("'…'");
                it.by_ref().find(|(j, _)| Some(*j) == last_single);
            }
            c => out.push(c),
        }
    }
    if let Some(i) = out.find("got ") {
        out.truncate(i + 4);
        out.push('…');
    }
    if out == m {
        return out;
    }
    out + &note(m)
}

/// The hash and the length of a text that was cut out of a message.
fn note(cut: &str) -> String {
    format!(" (detail sha256={}, {} bytes)", &crate::auth::sha256_hex(cut)[..16], cut.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrub_takes_out_quoted_text() {
        let s = |m| scrub(m, false);
        assert_eq!(s("limit must be at most 10000"), "limit must be at most 10000");
        let out = s(r#"text "a \"b\" c" has no searchable words"#);
        assert!(out.starts_with(r#"text "…" has no searchable words (detail sha256="#), "{out}");
        assert!(s(r#"x "unclosed secret"#).starts_with(r#"x "…" (detail"#));
        assert!(s("An invalid argument was passed: 'regex: don't .*secret'").starts_with("An invalid argument was passed: '…' (detail"));
        assert!(s(r#"attribute "p": value must be a string, number or boolean, got [1, {"k": 2}]"#).starts_with(r#"attribute "…": value must be a string, number or boolean, got … (detail"#));
        // Fixed names in backquotes stay, unless asked.
        assert_eq!(s("each `and`, `or`"), "each `and`, `or`");
        assert!(scrub("unknown field `secret`, expected `a`", true).starts_with("unknown field `…`, expected `…` (detail"));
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
        assert!(e(r#"{"a": "secret"}"#).starts_with("a value of the wrong type, expected u64 at line 1 column 14 (detail"));
        // No expected part in serde's message: a value that brings its own is not kept.
        #[derive(serde::Deserialize, Debug)]
        #[serde(deny_unknown_fields)]
        struct Empty {}
        let m = json(&serde_json::from_str::<Empty>(r#"{"x, expected `secret`": 1}"#).unwrap_err());
        assert!(m.starts_with("an unknown field at line 1") && !m.contains("secret"), "{m}");
        assert_eq!(e("{}"), "missing field `a` at line 1 column 2");
        assert_eq!(e(r#"{"a": 1, "a": 2}"#), "duplicate field `a` at line 1 column 12");
        assert_eq!(e("{"), "EOF while parsing an object at line 1 column 1");
    }
}
