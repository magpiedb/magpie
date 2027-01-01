//! What a person types into the query API, made into the JSON of the engine (ANU-100, D403 to D407).
//! Here, in the server, before the JSON becomes the core types: the library (Node, Python, Rust) keeps the strict
//! shape of `crates/core/src/query.rs`.
//!
//! A body is first read as it is. Only when that fails, it is read again with these forms made plain:
//! - A time (`from`, `to`, anywhere in the body but under `attributes`) as a text: `"1h"` (back from now: `s`, `m`,
//!   `h`, `d`, `w`, also `"1h ago"`, `"now-1h"`), `"now"`, a date `"2026-12-10"` (UTC), a date and time
//!   `"2026-12-10T09:30:00Z"` (an offset `+05:30`; none is UTC), or ms as a text. A number stays ms.
//! - `"text": "refund"` (and `inputText`, `outputText`, `errorText`): the short form of `{"words": "refund"}`.
//! - `q`: the search syntax of the web viewer (`web/viewer/src/lib/search.ts`, D-ui-5, D-ui-10), with the same
//!   meaning: `parse` is a port of it. Its conditions are added to `filter` (with `and`).
//! - A condition at the top of the body that is not a field of the request but of its filter (`{"text": "refund",
//!   "from": "1h"}`): moved into `filter` (with `and`). On a trace list, the conditions of one span (`text`,
//!   `inputText`, `outputText`, `model`, `kind`) become one `anySpan`: all of them on one span.
//! - `POST /v1/traces/why`: `q` and the conditions of a trace list stand inside its two groups, `a` and `b`.
//! - A short form that is `null` is not there, as any field. A condition that is at the top AND in `filter`: both must
//!   hold, on every route (D673). Two users that are not the same match nothing.
//!
//! So a body that the engine reads gives the same answer as before, and a 400 of a body that cannot be read says
//! what to write instead (an example of the route). A message never quotes the request (D262).

use std::sync::LazyLock;
use std::time::{SystemTime, UNIX_EPOCH};

use axum::http::StatusCode;
use magpiedb::{Filter, SessionFilter, Span, TraceFilter, WhyGroup};
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::{json, Map, Value};

use crate::api::ApiError;

/// What the request is about: where `q` and the conditions at the top go.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Shape {
    /// `filter` is a span filter: /v1/search, /v1/count, /v1/aggregate, /v1/export.
    Spans,
    /// `filter` is a trace filter: /v1/traces/find.
    Traces,
    /// `filter` is a session filter: /v1/sessions/find (no `q`).
    Sessions,
    /// `a` and `b` are groups of traces, each with the forms of `Traces`: /v1/traces/why.
    Groups,
    /// Times and short texts only.
    Plain,
}

/// The most levels of a body that is read again. A deeper body is refused as it is: a filter has at most 32 levels
/// (D107), and the plain reader of a `Value` calls itself for each level (F65).
const MAX_DEPTH: usize = 40;

/// What a time is, for a message (never the value that was sent).
pub(crate) const TIME_FORMS: &str = "ms since 1970 (1796895000000), a day or a day and time in UTC or with an offset (2026-12-10, 2026-12-10T09:30:00Z, 2026-12-10T15:00:00+05:30), or a time back from now (now, 30s, 15m, 1h, 7d, 2w)";

pub(crate) fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

/// A request body -> a request. An empty body is `{}`. `example`: a body of this route, for the message of a 400.
/// `max_items`: the longest list of a body (D271, `Caps::items`); the body as sent was counted when it was read
/// (`api::Text`), the body made here from a short form (`"text": "..."`, `q`) is counted again.
pub(crate) fn read<T: DeserializeOwned + Send>(body: &[u8], shape: Shape, example: &str, max_items: u64) -> Result<T, ApiError> {
    read_at(body, shape, example, now_ms(), max_items)
}

pub(crate) fn read_at<T: DeserializeOwned + Send>(body: &[u8], shape: Shape, example: &str, now: i64, max_items: u64) -> Result<T, ApiError> {
    let body: &[u8] = if body.iter().all(u8::is_ascii_whitespace) { b"{}" } else { body };
    let first = match magpiedb::internals::read_json::<T>(body) {
        Ok(v) => return Ok(v),
        Err(e) => e,
    };
    let as_it_is = || bad(&first, example, true);
    if depth(body) > MAX_DEPTH {
        return Err(as_it_is());
    }
    let Ok(text) = std::str::from_utf8(body) else { return Err(as_it_is()) };
    let Ok(mut v) = magpiedb::internals::plain_json(text) else { return Err(as_it_is()) };
    let mut changed = false;
    let said = |e| ApiError(StatusCode::BAD_REQUEST, format!("bad request body: {e}. For example: {example}"));
    // The times first: a time at the top and one in the filter are compared below.
    plain(&mut v, now, &mut changed).map_err(said)?;
    if let Value::Object(m) = &mut v {
        take_q(m, shape, &mut changed).map_err(said)?;
        lift::<T>(m, shape, &mut changed);
        for group in ["a", "b"].into_iter().filter(|_| shape == Shape::Groups) {
            if let Some(Value::Object(g)) = m.get_mut(group) {
                take_q(g, Shape::Traces, &mut changed).map_err(said)?;
                lift::<WhyGroup>(g, Shape::Traces, &mut changed);
            }
        }
    }
    if !changed {
        return Err(as_it_is());
    }
    let text = serde_json::to_vec(&v).map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    // A short text is a `words` text now: its parts count against the limit as if it had been sent so.
    let items = crate::budget::json(&text, 0).items;
    if items > max_items {
        return Err(ApiError(StatusCode::PAYLOAD_TOO_LARGE, crate::genai::list_too_long(items, max_items)));
    }
    // The place of an error is in the text made here, not in the body that was sent: left out.
    magpiedb::internals::read_json::<T>(&text).map_err(|e| bad(&e, example, false))
}

fn bad(e: &serde_json::Error, example: &str, place: bool) -> ApiError {
    let mut m = crate::redact::json(e);
    if !place {
        if let Some((head, _)) = m.split_once(" at line ") {
            m = head.to_string();
        }
    }
    ApiError(StatusCode::BAD_REQUEST, format!("bad request body: {m}. For example: {example}"))
}

/// The levels of a JSON text (strings skipped).
fn depth(text: &[u8]) -> usize {
    let (mut d, mut max, mut in_str, mut esc) = (0usize, 0usize, false, false);
    for &b in text {
        if in_str {
            match (esc, b) {
                (true, _) => esc = false,
                (false, b'\\') => esc = true,
                (false, b'"') => in_str = false,
                _ => {}
            }
            continue;
        }
        match b {
            b'"' => in_str = true,
            b'{' | b'[' => {
                d += 1;
                max = max.max(d);
            }
            b'}' | b']' => d = d.saturating_sub(1),
            _ => {}
        }
    }
    max
}

/// Times as text -> ms; `"text": "..."` -> `{"words": "..."}`. Not under `attributes` (values of the spans).
fn plain(v: &mut Value, now: i64, changed: &mut bool) -> Result<(), String> {
    match v {
        Value::Object(m) => {
            for (k, x) in m.iter_mut() {
                match (k.as_str(), &*x) {
                    ("attributes", _) => continue,
                    ("from" | "to", Value::String(s)) => {
                        *x = time(s, now).ok_or_else(|| format!("{k} must be a time: {TIME_FORMS}"))?.into();
                        *changed = true;
                    }
                    ("text" | "inputText" | "outputText" | "errorText", Value::String(s)) => {
                        *x = json!({ "words": s });
                        *changed = true;
                    }
                    _ => plain(x, now, changed)?,
                }
            }
        }
        Value::Array(a) => {
            for x in a {
                plain(x, now, changed)?;
            }
        }
        _ => {}
    }
    Ok(())
}

/// A time as a person writes it -> ms since 1970 (`TIME_FORMS`). None: not a time.
pub(crate) fn time(s: &str, now: i64) -> Option<i64> {
    let s = s.trim();
    if s.eq_ignore_ascii_case("now") {
        return Some(now);
    }
    if let Some(ms) = s.strip_prefix('-').map_or(s, |r| r).bytes().all(|b| b.is_ascii_digit()).then(|| s.parse::<i64>().ok()).flatten() {
        return Some(ms);
    }
    if let Some(back) = back(s) {
        return now.checked_sub(back);
    }
    datetime(s)
}

/// `15m`, `1h ago`, `now-1h`, `-1h` -> ms back from now.
fn back(s: &str) -> Option<i64> {
    let lower = s.to_ascii_lowercase();
    let mut s = lower.as_str();
    s = s.strip_suffix(" ago").unwrap_or(s).trim();
    s = s.strip_prefix("now").map_or(s, |r| r.trim_start()).trim_start_matches('-').trim();
    let unit_at = s.find(|c: char| !c.is_ascii_digit())?;
    let (n, unit) = s.split_at(unit_at);
    let n: i64 = n.parse().ok()?;
    let ms: i64 = match unit.trim() {
        "ms" => 1,
        "s" | "sec" | "secs" | "second" | "seconds" => 1000,
        "m" | "min" | "mins" | "minute" | "minutes" => 60_000,
        "h" | "hr" | "hrs" | "hour" | "hours" => 3_600_000,
        "d" | "day" | "days" => 86_400_000,
        "w" | "week" | "weeks" => 604_800_000,
        _ => return None,
    };
    n.checked_mul(ms)
}

/// `2026-12-10`, `2026-12-10T09:30`, `2026-12-10 09:30:00.5Z`, `2026-12-10T15:00:00+05:30` -> ms. No offset: UTC.
fn datetime(s: &str) -> Option<i64> {
    let day = magpiedb_day(s.get(..10)?)?;
    let rest = &s[10..];
    if rest.is_empty() {
        return Some(day);
    }
    let rest = rest.strip_prefix(['T', 't', ' '])?;
    // The offset: Z, or +hh:mm / -hh:mm / +hhmm / +hh at the end.
    let (clock, offset_ms) = if let Some(c) = rest.strip_suffix(['Z', 'z']) {
        (c, 0)
    } else if let Some(i) = rest.rfind(['+', '-']) {
        let (c, off) = rest.split_at(i);
        let sign = if off.starts_with('-') { -1 } else { 1 };
        let digits: String = off[1..].chars().filter(|c| *c != ':').collect();
        if !(digits.len() == 2 || digits.len() == 4) || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let (h, m): (i64, i64) = (digits[..2].parse().ok()?, if digits.len() == 4 { digits[2..].parse().ok()? } else { 0 });
        if h > 23 || m > 59 {
            return None;
        }
        (c, sign * (h * 3_600_000 + m * 60_000))
    } else {
        (rest, 0)
    };
    let num = |p: &str| (!p.is_empty() && p.len() <= 2 && p.bytes().all(|b| b.is_ascii_digit())).then(|| p.parse::<i64>().ok()).flatten();
    let mut parts = clock.splitn(3, ':');
    let h = num(parts.next()?)?;
    let m = num(parts.next()?)?;
    let (sec, ms) = match parts.next() {
        None => (0, 0),
        Some(sec) => {
            let (whole, frac) = sec.split_once('.').unwrap_or((sec, ""));
            if !frac.bytes().all(|b| b.is_ascii_digit()) || (sec.contains('.') && frac.is_empty()) {
                return None;
            }
            let ms = format!("{:0<3}", &frac[..frac.len().min(3)]).parse::<i64>().ok()?;
            (num(whole)?, ms)
        }
    };
    if h > 23 || m > 59 || sec > 60 {
        return None;
    }
    Some(day + h * 3_600_000 + m * 60_000 + sec * 1000 + ms - offset_ms)
}

/// `YYYY-MM-DD` -> ms at the start of the day (UTC).
fn magpiedb_day(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    let num = |r: std::ops::Range<usize>| s.get(r).filter(|p| p.bytes().all(|c| c.is_ascii_digit())).and_then(|p| p.parse::<i64>().ok());
    let (y, m, d) = (num(0..4)?, num(5..7)?, num(8..10)?);
    let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    let days = [31, if leap { 29 } else { 28 }, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    if !(1..=12).contains(&m) || d < 1 || d > days[(m - 1) as usize] {
        return None;
    }
    // H. Hinnant's days_from_civil.
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some((era * 146_097 + doe - 719_468) * 86_400_000)
}

/// ms -> `2026-12-10T09:30:00.000Z`.
pub(crate) fn iso(ms: i64) -> String {
    let s = crate::import::iso(ms);
    format!("{}.{:03}Z", s.strip_suffix('Z').unwrap_or(&s), ms.rem_euclid(1000))
}

// ---- q: the search syntax of the viewer (web/viewer/src/lib/search.ts) ----

/// The fields of a `key:value` part, and the other names of some.
const FIELDS: &[&str] = &["model", "kind", "service", "env", "user", "session", "name", "tag", "trace"];
const ALIASES: &[(&str, &str)] = &[("environment", "env"), ("userid", "user"), ("sessionid", "session"), ("traceid", "trace")];
/// `PREFIX_LAST_MIN` of the viewer (D-ui-10).
const PREFIX_LAST_MIN: usize = 3;

/// A search text, read as the viewer reads it (`parse` in search.ts).
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Parsed {
    /// Text conditions of one span, in order: `{"words": ..}`, `{"phrase": ..}`, `{"contains": ..}`, `{"prefix": ..}`.
    pub texts: Vec<Value>,
    /// (field, value); a field given twice: the last.
    pub fields: Vec<(&'static str, String)>,
    pub errors: bool,
}

impl Parsed {
    fn field(&self, f: &str) -> Option<&str> {
        self.fields.iter().find(|(k, _)| *k == f).map(|(_, v)| v.as_str())
    }
}

/// The parts of a search text, as the viewer's regex `(?:[^\s"]+:)?"[^"]*"?|\S+` finds them: a quoted part stays
/// one part, with the key before it.
fn parts(q: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut i = 0;
    let b = q;
    while i < b.len() {
        let c = b[i..].chars().next().unwrap();
        if c.is_whitespace() {
            i += c.len_utf8();
            continue;
        }
        // The run of characters that are not a space and not a quote.
        let run_end = b[i..].find(|c: char| c.is_whitespace() || c == '"').map_or(b.len(), |j| i + j);
        let run = &b[i..run_end];
        if b[run_end..].starts_with('"') && (run.is_empty() || run.ends_with(':')) {
            // `key:"..."` or `"..."`: to the next quote (or the end), and that quote.
            let open = run_end + 1;
            let end = b[open..].find('"').map_or(b.len(), |j| open + j + 1);
            out.push(&b[i..end]);
            i = end;
            continue;
        }
        let end = b[i..].find(char::is_whitespace).map_or(b.len(), |j| i + j);
        out.push(&b[i..end]);
        i = end;
    }
    out
}

fn unquote(s: &str) -> &str {
    let s = s.strip_prefix('"').unwrap_or(s);
    s.strip_suffix('"').unwrap_or(s)
}

/// The length (in UTF-16 units, as JavaScript counts) of the last run of letters and digits.
fn last_run(s: &str) -> usize {
    static RUN: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"[\p{L}\p{N}]+").expect("regex"));
    RUN.find_iter(s).last().map_or(0, |m| m.as_str().encode_utf16().count())
}

/// The viewer's `parse`.
pub(crate) fn parse(q: &str) -> Parsed {
    let mut out = Parsed::default();
    let mut words: Vec<&str> = Vec::new();
    let all: Vec<&str> = parts(q.trim()).into_iter().filter(|p| *p != "AND").collect();
    let last = all.len().wrapping_sub(1);
    for (i, p) in all.iter().copied().enumerate() {
        // `^([A-Za-z]+):(.+)$`
        let letters = p.bytes().take_while(u8::is_ascii_alphabetic).count();
        if letters > 0 && p[letters..].starts_with(':') && p.len() > letters + 1 {
            let key = p[..letters].to_ascii_lowercase();
            let value = unquote(&p[letters + 1..]).trim();
            if key == "is" && ["error", "errors", "failed"].iter().any(|w| value.eq_ignore_ascii_case(w)) {
                out.errors = true;
                continue;
            }
            let field = FIELDS.iter().find(|f| **f == key).copied().or_else(|| ALIASES.iter().find(|(a, _)| *a == key).map(|(_, f)| *f));
            if let (Some(f), false) = (field, value.is_empty()) {
                out.fields.retain(|(k, _)| *k != f);
                out.fields.push((f, value.to_string()));
                continue;
            }
        }
        if p.starts_with('"') {
            let phrase = unquote(p).trim();
            if !phrase.is_empty() {
                out.texts.push(json!({ "phrase": phrase }));
            }
            continue;
        }
        let stripped = p.replace('*', "");
        if p.starts_with('*') && !stripped.is_empty() {
            out.texts.push(json!({ "contains": stripped }));
            continue;
        }
        if p.ends_with('*') && !stripped.is_empty() {
            out.texts.push(json!({ "prefix": stripped }));
            continue;
        }
        if i == last && !p.contains('*') && last_run(p) >= PREFIX_LAST_MIN {
            out.texts.push(json!({ "prefix": p }));
            continue;
        }
        words.push(p);
    }
    if !words.is_empty() {
        out.texts.insert(0, json!({ "words": words.join(" ") }));
    }
    out
}

/// The text parts as one span condition: `{"text": ..}` or `{"and": [{"text": ..}, ..]}` (every part, in one span).
fn texts(p: &Parsed) -> Option<Value> {
    match p.texts.len() {
        0 => None,
        1 => Some(json!({ "text": p.texts[0] })),
        _ => Some(json!({ "and": p.texts.iter().map(|t| json!({ "text": t })).collect::<Vec<_>>() })),
    }
}

/// A search text as a trace filter: the viewer's `traceQuery` (search.ts).
pub(crate) fn trace_filter(p: &Parsed) -> Value {
    let mut f = Map::new();
    if p.errors {
        f.insert("hasError".into(), true.into());
    }
    for (field, key) in [("user", "userId"), ("session", "sessionId"), ("name", "name"), ("service", "service"), ("env", "environment"), ("tag", "tag"), ("trace", "traceId")] {
        if let Some(v) = p.field(field) {
            f.insert(key.into(), v.into());
        }
    }
    let mut any: Vec<Value> = texts(p).into_iter().collect();
    for field in ["model", "kind"] {
        if let Some(v) = p.field(field) {
            any.push(json!({ field: v }));
        }
    }
    if !any.is_empty() {
        f.insert("anySpan".into(), any.into());
    }
    Value::Object(f)
}

/// A search text as a span filter: every condition on the span itself (`name` is the span's name).
pub(crate) fn span_filter(p: &Parsed) -> Value {
    let mut f = match texts(p) {
        Some(Value::Object(m)) => m,
        _ => Map::new(),
    };
    if p.errors {
        f.insert("hasError".into(), true.into());
    }
    for (field, key) in [
        ("model", "model"),
        ("kind", "kind"),
        ("user", "userId"),
        ("session", "sessionId"),
        ("name", "name"),
        ("service", "service"),
        ("env", "environment"),
        ("tag", "tag"),
        ("trace", "traceId"),
    ] {
        if let Some(v) = p.field(field) {
            f.insert(key.into(), v.into());
        }
    }
    Value::Object(f)
}

/// Adds a condition to `filter` with `and` (a filter that is not an object is left as it is: its own error).
fn push_and(m: &mut Map<String, Value>, cond: Value) {
    let f = m.entry("filter").or_insert_with(|| Value::Object(Map::new()));
    if f.is_null() {
        *f = Value::Object(Map::new());
    }
    let Value::Object(f) = f else { return };
    let and = f.entry("and").or_insert_with(|| Value::Array(Vec::new()));
    if and.is_null() {
        *and = Value::Array(Vec::new());
    }
    if let Value::Array(a) = and {
        a.push(cond);
    }
}

fn take_q(m: &mut Map<String, Value>, shape: Shape, changed: &mut bool) -> Result<(), String> {
    let Some(q) = m.remove("q") else { return Ok(()) };
    *changed = true;
    if q.is_null() {
        return Ok(());
    }
    let Value::String(q) = q else { return Err("q must be a text in the search syntax of the viewer (refund model:gpt-6.2-sol is:error)".into()) };
    let p = parse(&q);
    match shape {
        Shape::Spans => push_and(m, span_filter(&p)),
        Shape::Traces => push_and(m, trace_filter(&p)),
        _ => return Err("q is taken by POST /v1/search, /v1/count, /v1/aggregate, /v1/export and /v1/traces/find, and by the groups a and b of /v1/traces/why".into()),
    }
    Ok(())
}

/// Does the type `T` have this JSON field? (A type that refuses unknown fields says so for `{"key": null}`.) Only on
/// the way of a body that could not be read, so a new field of the engine is known here at once.
fn has_field<T: DeserializeOwned + Send>(key: &str) -> bool {
    let text = format!("{{{}:null}}", Value::String(key.to_string()));
    match magpiedb::internals::read_json::<T>(text.as_bytes()) {
        Ok(_) => true,
        Err(e) => !e.to_string().starts_with("unknown field"),
    }
}

/// Moves the conditions at the top of a body that are not fields of the request `T` into its filter. One that is `null`
/// is no condition.
fn lift<T: DeserializeOwned + Send>(m: &mut Map<String, Value>, shape: Shape, changed: &mut bool) {
    if matches!(shape, Shape::Plain | Shape::Groups) {
        return;
    }
    let keys: Vec<String> = m.keys().filter(|k| !has_field::<T>(k)).cloned().collect();
    let (mut own, mut span) = (Map::new(), Map::new());
    for k in keys {
        let to = match shape {
            Shape::Spans if has_field::<Filter>(&k) => &mut own,
            Shape::Traces if has_field::<TraceFilter>(&k) => &mut own,
            Shape::Traces if has_field::<Filter>(&k) => &mut span,
            Shape::Sessions if has_field::<SessionFilter>(&k) => &mut own,
            _ => continue,
        };
        let v = m.remove(&k).expect("a key of m");
        *changed = true;
        if !v.is_null() {
            to.insert(k, v);
        }
    }
    if !span.is_empty() {
        own.insert("anySpan".into(), Value::Array(vec![Value::Object(span)]));
    }
    if own.is_empty() {
        return;
    }
    if shape == Shape::Sessions {
        let f = m.entry("filter").or_insert_with(|| Value::Object(Map::new()));
        if f.is_null() {
            *f = Value::Object(Map::new());
        }
        if let Value::Object(f) = f {
            own.into_iter().for_each(|(k, v)| both(f, &k, v));
        }
        return;
    }
    push_and(m, Value::Object(own));
}

/// Adds the condition `k: v` to a session filter, which has no `and`: what the filter has already holds too.
fn both(f: &mut Map<String, Value>, k: &str, v: Value) {
    let Some(old) = f.get(k).filter(|old| !old.is_null() && **old != v) else {
        f.insert(k.to_string(), v);
        return;
    };
    match (k, old.as_i64(), v.as_i64()) {
        ("from", Some(a), Some(b)) => drop(f.insert(k.into(), a.max(b).into())),
        ("to", Some(a), Some(b)) => drop(f.insert(k.into(), a.min(b).into())),
        // Two users: a session has one, so none matches. A range with nothing in it says that.
        ("userId", ..) if old.is_string() && v.is_string() => f.extend([("from".to_string(), 0.into()), ("to".to_string(), 0.into())]),
        // One of the two has a wrong type: that one stays, and the reader refuses it.
        ("userId", ..) if !old.is_string() => {}
        ("from" | "to", None, _) => {}
        _ => drop(f.insert(k.into(), v)),
    }
}

// ---- answers a person can read (D406) ----

/// Adds to a list answer (`traces`, `spans`, `sessions`, `session` and the answer itself) the fields a person reads next to the
/// raw numbers: `startedAtIso`, `endedAtIso` (UTC, ms) and `costUsd`, `inputCostUsd`, `outputCostUsd` (US dollars,
/// next to `costNanos`, `inputCostNanos`, `outputCostNanos`, or next to `cost`, `inputCost`, `outputCost` of a span,
/// which are in dollars; left out when 0). The raw fields stay as they are.
pub(crate) fn readable(v: &mut Value) {
    let Value::Object(top) = v else { return };
    add_readable(top);
    if let Some(Value::Object(o)) = top.get_mut("session") {
        add_readable(o);
    }
    for list in ["traces", "spans", "sessions"] {
        if let Some(Value::Array(items)) = top.get_mut(list) {
            for item in items {
                if let Value::Object(o) = item {
                    add_readable(o);
                }
            }
        }
    }
}

fn add_readable(o: &mut Map<String, Value>) {
    for (raw, iso_key) in [("startedAt", "startedAtIso"), ("endedAt", "endedAtIso")] {
        if let Some(ms) = o.get(raw).and_then(Value::as_i64) {
            o.insert(iso_key.into(), iso(ms).into());
        }
    }
    for (raw, usd) in [("costNanos", "costUsd"), ("inputCostNanos", "inputCostUsd"), ("outputCostNanos", "outputCostUsd")] {
        if let Some(n) = o.get(raw).and_then(Value::as_u64).filter(|n| *n > 0) {
            o.insert(usd.into(), (n as f64 / 1e9).into());
        }
    }
    for (raw, usd) in [("cost", "costUsd"), ("inputCost", "inputCostUsd"), ("outputCost", "outputCostUsd")] {
        if let Some(n) = o.get(raw).and_then(Value::as_f64).filter(|n| *n > 0.0) {
            o.insert(usd.into(), n.into());
        }
    }
}

/// A span with its times as ISO dates next to the ms, and its costs under the names of the lists too (D674): `cost` of
/// a span is in dollars already, but a reader of a list knows `costUsd`. Left out when there is none, as in the lists.
/// Typed: a span holds free JSON of a client (`attributes`, `events`) that is never made a `Value` again here.
#[derive(Serialize)]
pub(crate) struct ReadableSpan {
    #[serde(flatten)]
    span: Span,
    #[serde(rename = "startedAtIso")]
    started: String,
    #[serde(rename = "endedAtIso", skip_serializing_if = "Option::is_none")]
    ended: Option<String>,
    #[serde(rename = "costUsd", skip_serializing_if = "Option::is_none")]
    cost: Option<f64>,
    #[serde(rename = "inputCostUsd", skip_serializing_if = "Option::is_none")]
    input_cost: Option<f64>,
    #[serde(rename = "outputCostUsd", skip_serializing_if = "Option::is_none")]
    output_cost: Option<f64>,
}

impl From<Span> for ReadableSpan {
    fn from(span: Span) -> ReadableSpan {
        let (started, ended) = (iso(span.started_at), span.ended_at.map(iso));
        let usd = |cost: Option<f64>| cost.filter(|c| *c > 0.0);
        let (cost, input_cost, output_cost) = (usd(span.cost), usd(span.input_cost), usd(span.output_cost));
        ReadableSpan { span, started, ended, cost, input_cost, output_cost }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use magpiedb::{SearchQuery, TraceQuery, WhyQuery};

    const NOW: i64 = 1_796_895_000_000; // 2026-12-10T09:30:00Z

    #[test]
    fn times_a_person_writes() {
        let day = 1_796_860_800_000; // 2026-12-10
        for (s, want) in [
            ("now", Some(NOW)),
            (" NOW ", Some(NOW)),
            ("1796895000000", Some(NOW)),
            ("-5", Some(-5)),
            ("15m", Some(NOW - 900_000)),
            ("1h", Some(NOW - 3_600_000)),
            ("1h ago", Some(NOW - 3_600_000)),
            ("now-1h", Some(NOW - 3_600_000)),
            ("now - 2 hours", Some(NOW - 7_200_000)),
            ("-30s", Some(NOW - 30_000)),
            ("7d", Some(NOW - 604_800_000)),
            ("2w", Some(NOW - 1_209_600_000)),
            ("250ms", Some(NOW - 250)),
            ("2026-12-10", Some(day)),
            ("2026-12-10T09:30:00Z", Some(NOW)),
            ("2026-12-10t09:30:00z", Some(NOW)),
            ("2026-12-10T09:30Z", Some(NOW)),
            ("2026-12-10 09:30:00", Some(NOW)),
            ("2026-12-10T09:30:00.250Z", Some(NOW + 250)),
            ("2026-12-10T09:30:00.25Z", Some(NOW + 250)),
            ("2026-12-10T09:30:00.123456Z", Some(NOW + 123)),
            ("2026-12-10T15:00:00+05:30", Some(NOW)),
            ("2026-12-10T04:30:00-0500", Some(NOW)),
            ("2026-12-10T10:30:00+01", Some(NOW)),
            ("1970-01-01T00:00:00Z", Some(0)),
            ("1969-12-31T23:59:59Z", Some(-1000)),
            // Not a time.
            ("", None),
            ("yesterday", None),
            ("1y", None),
            ("h", None),
            ("2026-02-30", None),
            ("2026-12-10T25:00:00Z", None),
            ("2026-12-10T09:30:00.Z", None),
            ("2026-12-10X09:30", None),
            ("2026-12-10T09:30:00+5", None),
            ("99999999999999999999", None),
            ("999999999999999999d", None),
        ] {
            assert_eq!(time(s, NOW), want, "{s:?}");
        }
        assert_eq!(iso(NOW + 7), "2026-12-10T09:30:00.007Z");
        assert_eq!(iso(-1), "1969-12-31T23:59:59.999Z");
    }

    /// The cases of the viewer's own test (web/viewer/src/lib/search.test.ts), with the same answers.
    #[test]
    fn the_syntax_of_the_viewer() {
        let p = |q: &str| parse(q);
        assert_eq!(p("refund policy").texts, vec![json!({"words": "refund"}), json!({"prefix": "policy"})]);
        assert_eq!(p("refund pol").texts, vec![json!({"words": "refund"}), json!({"prefix": "pol"})]);
        assert_eq!(p("refund po").texts, vec![json!({"words": "refund po"})]);
        assert_eq!(p("gpt-4").texts, vec![json!({"words": "gpt-4"})], "a last run of 1 is not a prefix");
        assert_eq!(p("\"refund policy\"").texts, vec![json!({"phrase": "refund policy"})]);
        assert_eq!(p("\"kett\"").texts, vec![json!({"phrase": "kett"})]);
        assert_eq!(p("refu* *fund* *und").texts, vec![json!({"prefix": "refu"}), json!({"contains": "fund"}), json!({"contains": "und"})]);
        let x = p("model:gpt-5 user:\"Ana B\" is:error AND kind:tool_call env:prod session:s1 trace:t1 tag:vip name:checkout service:api refund");
        assert!(x.errors);
        assert_eq!(x.texts, vec![json!({"prefix": "refund"})]);
        assert_eq!(x.field("model"), Some("gpt-5"));
        assert_eq!(x.field("user"), Some("Ana B"));
        assert_eq!(x.field("env"), Some("prod"));
        assert_eq!(p("environment:prod userId:u sessionId:s traceId:t").fields, vec![("env", "prod".into()), ("user", "u".into()), ("session", "s".into()), ("trace", "t".into())]);
        assert!(p("is:FAILED").errors && p("is:errors").errors && !p("is:ok").errors);
        assert_eq!(p("is:ok").texts, vec![json!({"words": "is:ok"})], "an unknown key is a word");
        assert_eq!(p("http://x.io/a").texts, vec![json!({"words": "http://x.io/a"})]);
        assert_eq!(p("model:").texts, vec![json!({"prefix": "model:"})], "a key with no value is the last word");
        assert_eq!(p("model:a model:b").field("model"), Some("b"));
        assert_eq!(p("ab\"cd ef\"").texts, vec![json!({"words": "ab\"cd ef\""})], "a quote inside a word is a character");
        assert_eq!(p("\"open").texts, vec![json!({"phrase": "open"})]);
        assert_eq!(p("").texts, Vec::<Value>::new());
        assert_eq!(p("***").texts, vec![json!({"words": "***"})]);
        // A last run of letters: Unicode letters count, as \p{L} of JavaScript.
        assert_eq!(p("日本語").texts, vec![json!({"prefix": "日本語"})]);
    }

    #[test]
    fn a_body_a_person_writes_reads_as_the_engine_reads_it() {
        let read = |body: &str, shape: Shape| -> Result<Value, String> {
            match shape {
                Shape::Traces => read_at::<TraceQuery>(body.as_bytes(), shape, "{}", NOW, u64::MAX).map(|q| serde_json::to_value(q).unwrap()),
                _ => read_at::<SearchQuery>(body.as_bytes(), shape, "{}", NOW, u64::MAX).map(|q| serde_json::to_value(q).unwrap()),
            }
            .map_err(|e| e.1)
        };
        let same = |a: &str, b: &str, shape: Shape| assert_eq!(read(a, shape).unwrap(), read(b, shape).unwrap(), "{a} vs {b}");
        same(r#"{"filter": {"from": "1h", "text": "refund"}}"#, &format!(r#"{{"filter": {{"from": {}, "text": {{"words": "refund"}}}}}}"#, NOW - 3_600_000), Shape::Spans);
        same(r#"{"text": "refund", "from": "1h", "limit": 5}"#, &format!(r#"{{"filter": {{"and": [{{"text": {{"words": "refund"}}, "from": {}}}]}}, "limit": 5}}"#, NOW - 3_600_000), Shape::Spans);
        same(r#"{"q": "refund model:m is:error"}"#, r#"{"filter": {"and": [{"text": {"words": "refund"}, "model": "m", "hasError": true}]}}"#, Shape::Spans);
        // Only the LAST part is the start of a word (search.ts `parse`, D-ui-10).
        same(r#"{"q": "model:m is:error refund"}"#, r#"{"filter": {"and": [{"text": {"prefix": "refund"}, "model": "m", "hasError": true}]}}"#, Shape::Spans);
        same(
            r#"{"q": "refund model:m user:u is:error", "from": "2026-12-10", "limit": 3}"#,
            r#"{"filter": {"and": [{"hasError": true, "userId": "u", "anySpan": [{"text": {"words": "refund"}}, {"model": "m"}]}, {"from": 1796860800000}]}, "limit": 3}"#,
            Shape::Traces,
        );
        same(r#"{"text": "refund", "model": "m", "userId": "u"}"#, r#"{"filter": {"and": [{"userId": "u", "anySpan": [{"text": {"words": "refund"}, "model": "m"}]}]}}"#, Shape::Traces);
        // One field (ANU-162): the same short forms. On a trace list both stand in ONE anySpan, so on one span.
        same(r#"{"filter": {"inputText": "a b", "not": {"outputText": "c"}}}"#, r#"{"filter": {"inputText": {"words": "a b"}, "not": {"outputText": {"words": "c"}}}}"#, Shape::Spans);
        same(r#"{"inputText": "a", "outputText": {"phrase": "b c"}}"#, r#"{"filter": {"and": [{"inputText": {"words": "a"}, "outputText": {"phrase": "b c"}}]}}"#, Shape::Spans);
        same(
            r#"{"inputText": "a", "outputText": "b", "userId": "u"}"#,
            r#"{"filter": {"and": [{"userId": "u", "anySpan": [{"inputText": {"words": "a"}, "outputText": {"words": "b"}}]}]}}"#,
            Shape::Traces,
        );
        // The search syntax has no such key: it stays a word.
        same(r#"{"q": "inputText:a b"}"#, r#"{"filter": {"and": [{"text": {"words": "inputText:a b"}}]}}"#, Shape::Spans);
        // A value of an attribute of that name is a value.
        same(r#"{"filter": {"attributes": {"inputText": "a"}, "to": "now"}}"#, &format!(r#"{{"filter": {{"attributes": {{"inputText": "a"}}, "to": {NOW}}}}}"#), Shape::Spans);
        same(r#"{"q": "a b", "filter": {"and": [{"tag": "x"}]}}"#, r#"{"filter": {"and": [{"tag": "x"}, {"text": {"words": "a b"}}]}}"#, Shape::Spans);
        // A value of an attribute named from is a value, not a time.
        same(r#"{"filter": {"attributes": {"from": "1h"}, "to": "now"}}"#, &format!(r#"{{"filter": {{"attributes": {{"from": "1h"}}, "to": {NOW}}}}}"#), Shape::Spans);
        // Errors say what to write.
        let e = read(r#"{"filter": {"from": "yesterday"}}"#, Shape::Spans).unwrap_err();
        assert!(e.contains("from must be a time") && e.contains("15m") && !e.contains("yesterday"), "{e}");
        let e = read(r#"{"q": 5}"#, Shape::Spans).unwrap_err();
        assert!(e.contains("q must be a text"), "{e}");
        let e = read(r#"{"bogus": 1}"#, Shape::Spans).unwrap_err();
        assert!(e.contains("an unknown field") && e.contains("For example: {}") && !e.contains("bogus"), "{e}");
        let e = read(r#"{"q": "x", "bogus": 1}"#, Shape::Spans).unwrap_err();
        assert!(e.contains("an unknown field") && !e.contains(" at line "), "{e}");
        let e = read(r#"{"q": "x"}"#, Shape::Plain).unwrap_err();
        assert!(e.contains("q is taken by"), "{e}");
        let deep = format!("{{\"filter\": {}{{\"from\": \"1h\"}}{}}}", "{\"not\": ".repeat(50), "}".repeat(50));
        let e = read(&deep, Shape::Spans).unwrap_err();
        assert!(!e.contains("from must be"), "a deep body is refused as it is: {e}");
    }

    /// `POST /v1/traces/why`: the short forms stand inside each group, never next to `a` and `b`.
    #[test]
    fn the_groups_of_why_take_the_short_forms_of_a_trace_search() {
        let read = |body: &str| read_at::<WhyQuery>(body.as_bytes(), Shape::Groups, "{}", NOW, u64::MAX).map(|q| serde_json::to_value(q).unwrap()).map_err(|e| e.1);
        let same = |a: &str, b: &str| assert_eq!(read(a).unwrap(), read(b).unwrap(), "{a} vs {b}");
        same(
            r#"{"a": {"hasError": true, "from": "24h"}, "limit": 3}"#,
            &format!(r#"{{"a": {{"filter": {{"and": [{{"hasError": true, "from": {}}}]}}}}, "limit": 3}}"#, NOW - 86_400_000),
        );
        same(
            r#"{"a": {"q": "refund user:u is:error"}, "b": {"userId": "v", "model": "m"}}"#,
            r#"{"a": {"filter": {"and": [{"hasError": true, "userId": "u", "anySpan": [{"text": {"words": "refund"}}]}]}}, "b": {"filter": {"and": [{"userId": "v", "anySpan": [{"model": "m"}]}]}}}"#,
        );
        same(
            r#"{"a": {"inputText": "refund", "outputText": "sorry"}}"#,
            r#"{"a": {"filter": {"and": [{"anySpan": [{"inputText": {"words": "refund"}, "outputText": {"words": "sorry"}}]}]}}}"#,
        );
        same(r#"{"a": {"traceIds": ["x"], "from": "now"}}"#, &format!(r#"{{"a": {{"traceIds": ["x"], "filter": {{"and": [{{"from": {NOW}}}]}}}}}}"#));
        for (body, says) in [
            (r#"{"a": {"hasError": true}, "hasError": true}"#, "an unknown field"),
            (r#"{"q": "refund"}"#, "q is taken by"),
            (r#"{"a": {"q": 5}}"#, "q must be a text"),
            (r#"{"a": {"from": "yesterday"}}"#, "from must be a time"),
            (r#"{"a": {"bogus": 1}}"#, "an unknown field"),
            (r#"{"a": 1, "b": {"from": "1h"}}"#, ""),
        ] {
            let e = read(body).unwrap_err();
            assert!(e.contains(says) && !e.contains("bogus") && !e.contains("yesterday"), "{body}: {e}");
        }
    }

    #[test]
    fn readable_fields_are_added_and_the_raw_ones_stay() {
        let mut v = json!({"count": 1, "traces": [{"startedAt": NOW, "endedAt": NOW + 1500, "costNanos": 1_455_000, "inputCostNanos": 0}], "spans": [{"startedAt": 0}]});
        readable(&mut v);
        assert_eq!(
            v,
            json!({"count": 1, "traces": [{"startedAt": NOW, "endedAt": NOW + 1500, "costNanos": 1_455_000, "inputCostNanos": 0, "startedAtIso": "2026-12-10T09:30:00.000Z", "endedAtIso": "2026-12-10T09:30:01.500Z", "costUsd": 0.001455}], "spans": [{"startedAt": 0, "startedAtIso": "1970-01-01T00:00:00.000Z"}]})
        );
        let mut s = Span::new("t", "s", "k", NOW);
        s.attributes = Some(json!({"startedAt": 5}));
        let text = serde_json::to_string(&ReadableSpan::from(s)).unwrap();
        assert!(text.contains(r#""startedAtIso":"2026-12-10T09:30:00.000Z""#) && text.contains(r#""attributes":{"startedAt":5}"#) && !text.contains("endedAtIso"), "{text}");
        assert!(!text.contains("Usd"), "{text}");
        let mut s = Span::new("t", "s", "k", NOW);
        (s.cost, s.input_cost, s.output_cost) = (Some(0.001455), Some(0.001455), Some(0.0));
        let text = serde_json::to_string(&ReadableSpan::from(s)).unwrap();
        assert!(text.ends_with(r#","costUsd":0.001455,"inputCostUsd":0.001455}"#), "{text}");
    }

    /// A session filter has no `and`, so `both` joins its fields one by one: a new field of the engine needs its rule
    /// there (else the condition at the top of a body would replace the one in `filter`).
    #[test]
    fn every_field_of_a_session_filter_has_its_rule() {
        let Value::Object(all) = serde_json::to_value(SessionFilter::default()).unwrap() else { unreachable!() };
        assert_eq!(all.keys().map(String::as_str).collect::<std::collections::BTreeSet<_>>(), ["from", "to", "userId"].into());
    }
}
