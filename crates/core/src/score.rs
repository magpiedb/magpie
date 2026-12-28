//! Scores: a number or a label on a trace, a span or a session, added at any time (an eval result, human feedback).

use serde::{Deserialize, Deserializer, Serialize};
use tantivy::schema::{Field, Value as _};
use tantivy::{TantivyDocument, Term};

use crate::span::{Fields, DOC_SCORE, MAX_ID};
use crate::{Error, Result};

/// What kind of result a score is. JSON: `"number"`, `"boolean"`, `"category"`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ScoreType {
    /// Any finite number. A score with no type is a number.
    Number,
    /// 0 (false) or 1 (true). Its average is the share of true.
    Boolean,
    /// The result is the label. The value is not used: it is not in an average or a percentile.
    Category,
}

impl ScoreType {
    pub(crate) const CATEGORY: &'static str = "category";

    fn name(self) -> &'static str {
        match self {
            ScoreType::Number => "number",
            ScoreType::Boolean => "boolean",
            ScoreType::Category => ScoreType::CATEGORY,
        }
    }
}

/// "No value": only a category may have none.
fn no_value() -> f64 {
    f64::NAN
}

/// `null` is "no value", like a missing field.
fn value_or_none<'de, D: Deserializer<'de>>(d: D) -> std::result::Result<f64, D::Error> {
    Ok(Option::<f64>::deserialize(d)?.unwrap_or(f64::NAN))
}

/// JSON: unknown fields are refused. Stored in the write log in this shape (see `Span`).
///
/// A score is on one target: a trace (`trace_id`), a span of a trace (`trace_id` and `span_id`), or a session
/// (`session_id`, and no `trace_id`). Scores with the same target, name, source, author and eval id replace each
/// other.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Score {
    /// Empty (in JSON: left out) for a score on a session.
    #[serde(default, deserialize_with = "crate::null_default", skip_serializing_if = "String::is_empty")]
    pub trace_id: String,
    /// None = the score is on the whole trace.
    #[serde(default)]
    pub span_id: Option<String>,
    /// The score is on this session, not on a trace. `Store::get_session_scores` lists it. It goes with
    /// `Store::delete_session`, and when a `delete_traces` or a `drop_before` removes the last trace of the session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    /// `helpfulness`, `hallucination`, ...
    pub name: String,
    /// A finite number. A category may have none (in JSON: left out or `null`; in Rust: NaN): it is stored as 0.
    #[serde(default = "no_value", deserialize_with = "value_or_none")]
    pub value: f64,
    /// For scores that are a category (`pass`, `fail`).
    #[serde(default)]
    pub label: Option<String>,
    /// The kind of giver: `human`, `llm-judge`, `code`, ... (free text).
    #[serde(default)]
    pub source: Option<String>,
    /// A comment, or the reason a judge gave.
    #[serde(default)]
    pub comment: Option<String>,
    /// None: a number, or a category when the score has a label and no value. Checked when the score is written:
    /// a boolean is 0 or 1, a category has a label.
    #[serde(default, rename = "type", skip_serializing_if = "Option::is_none")]
    pub score_type: Option<ScoreType>,
    /// Who gave it: a user id, or the name of a judge. Two authors can each have a score with one name on one target.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author_id: Option<String>,
    /// The eval that made it: an evaluator and its version, a score config, or one run of an experiment. Two runs
    /// with different ids keep one score each on the same target, so they can be compared.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub eval_id: Option<String>,
    /// Unix time, milliseconds.
    pub at: i64,
}

impl Score {
    pub fn new(trace_id: impl Into<String>, name: impl Into<String>, value: f64, at: i64) -> Score {
        Score {
            trace_id: trace_id.into(),
            span_id: None,
            session_id: None,
            name: name.into(),
            value,
            label: None,
            source: None,
            comment: None,
            score_type: None,
            author_id: None,
            eval_id: None,
            at,
        }
    }

    /// A score on a session.
    pub fn on_session(session_id: impl Into<String>, name: impl Into<String>, value: f64, at: i64) -> Score {
        Score { session_id: Some(session_id.into()), ..Score::new("", name, value, at) }
    }

    /// The score as the store keeps it, or why it is refused:
    /// - `""` in an optional field means "not set"; -0.0 is 0.0 (the index orders numbers by their bits, where
    ///   -0.0 < 0.0).
    /// - One target: a trace id, or a session id with no trace id and no span id.
    /// - No value (NaN): the score must have a label and may not be a number or a boolean. It becomes a category
    ///   with the value 0.
    /// - A boolean is 0 or 1. A category has a label.
    ///
    /// The write log keeps this form, so a record never holds a NaN (JSON has none).
    pub(crate) fn normalized(mut self) -> Result<Score> {
        for v in [&mut self.span_id, &mut self.session_id, &mut self.label, &mut self.source, &mut self.comment, &mut self.author_id, &mut self.eval_id] {
            if v.as_deref() == Some("") {
                *v = None;
            }
        }
        let on = match &self.session_id {
            Some(s) => format!("session {s:?}"),
            None => format!("trace {:?}", self.trace_id),
        };
        let bad = |m: &str| Err(Error::InvalidSpan(format!("score {:?} on {on}: {m}", self.name)));
        let sep = '\u{1f}'; // separates the parts of the key
        let parts = [Some(&self.trace_id), self.span_id.as_ref(), Some(&self.name), self.source.as_ref(), self.session_id.as_ref(), self.author_id.as_ref(), self.eval_id.as_ref()];
        if parts.into_iter().flatten().any(|p| p.contains(sep)) {
            return bad("ids, name, source, author and eval id must not contain U+001F");
        }
        match (&self.session_id, self.trace_id.is_empty()) {
            // the words of this error are older than scores on sessions: callers may know them
            (None, true) => return Err(Error::InvalidSpan("score: trace_id and name must not be empty (trace \"\"; a score on a session has a session_id and no trace_id)".into())),
            (None, false) if self.name.is_empty() => return Err(Error::InvalidSpan(format!("score: trace_id and name must not be empty (trace {:?})", self.trace_id))),
            (Some(_), false) => return bad("a score is on a trace or on a session, not on both"),
            (Some(_), true) if self.span_id.is_some() => return bad("a score on a session has no span_id"),
            _ => {}
        }
        if self.name.is_empty() {
            return bad("name must not be empty");
        }
        if self.value.is_nan() && self.label.is_some() && !matches!(self.score_type, Some(ScoreType::Number | ScoreType::Boolean)) {
            (self.value, self.score_type) = (0.0, Some(ScoreType::Category));
        }
        if !self.value.is_finite() {
            return bad("value must be a finite number (only a category, a score with a label, may have no value)");
        }
        self.value += 0.0;
        match self.score_type {
            Some(ScoreType::Boolean) if self.value != 0.0 && self.value != 1.0 => bad("a boolean score is 0 or 1"),
            Some(ScoreType::Category) if self.label.is_none() => bad("a category score needs a label"),
            _ => Ok(self),
        }
    }

    /// The rule of the key of a score that comes in: at most `MAX_ID` bytes. A longer key has no term in the index, so the
    /// score written again would be stored next to the first. `Store::write_scores` asks it before the log record is made.
    /// NOT in `normalized`: that one also reads the log and the undo of a commit, where a score of an older build can have
    /// such a key, and its store must open. The score must be normalized.
    pub(crate) fn check_key(&self) -> Result<()> {
        if self.key().len() <= MAX_ID {
            return Ok(());
        }
        let start = |s: &str| s.chars().take(64).collect::<String>();
        let on = match &self.session_id {
            Some(s) => format!("session {:?}", start(s)),
            None => format!("trace {:?}", start(&self.trace_id)),
        };
        Err(Error::InvalidSpan(format!("score {:?} on {on}: ids, name, source, author and eval id are longer than {MAX_ID} bytes together", start(&self.name))))
    }

    /// The text that identifies a score (`Fields::score_key`).
    ///
    /// A score with no session, author and eval id has the four parts that every key had before schema 8. Any of
    /// the three adds all three, so a key of one form never equals a key of the other.
    fn key(&self) -> String {
        let sep = '\u{1f}';
        let or_empty = |v: &Option<String>| v.clone().unwrap_or_default();
        let mut key = format!("{}{sep}{}{sep}{}{sep}{}", self.trace_id, or_empty(&self.span_id), self.name, or_empty(&self.source));
        if self.session_id.is_some() || self.author_id.is_some() || self.eval_id.is_some() {
            key += &format!("{sep}{}{sep}{}{sep}{}", or_empty(&self.session_id), or_empty(&self.author_id), or_empty(&self.eval_id));
        }
        key
    }
}

impl Fields {
    /// The term that identifies a score: writing the same key again replaces the score. `s` must be normalized.
    pub(crate) fn score_key(&self, s: &Score) -> Term {
        Term::from_field_text(self.sc_key, &s.key())
    }

    /// `s` as a document, with its key. Normalizes and checks it (`Score::normalized`).
    pub(crate) fn score_to_doc(&self, s: Score) -> Result<(Term, TantivyDocument)> {
        self.score_doc_as_it_is(s.normalized()?)
    }

    /// `score_to_doc` with no `Score::normalized`. ONLY for a score that comes out of a store (`Store::replay`, the
    /// rebuild of an upgrade in place): it is carried as it is.
    pub(crate) fn score_doc_as_it_is(&self, s: Score) -> Result<(Term, TantivyDocument)> {
        let key = self.score_key(&s);
        let mut d = TantivyDocument::default();
        d.add_u64(self.doc_type, DOC_SCORE);
        d.add_text(self.sc_key, key.value().as_str().unwrap_or_default());
        // A score on a session has no trace id field: no query by trace finds it.
        if !s.trace_id.is_empty() {
            d.add_text(self.trace_id, s.trace_id);
        }
        d.add_text(self.sc_name, s.name);
        d.add_f64(self.sc_value, s.value);
        d.add_i64(self.sc_at, s.at);
        for (field, v) in [
            (self.sc_span_id, s.span_id),
            (self.sc_label, s.label),
            (self.sc_source, s.source),
            (self.sc_comment, s.comment),
            (self.sc_session, s.session_id),
            (self.sc_type, s.score_type.map(|t| t.name().to_string())),
            (self.sc_author, s.author_id),
            (self.sc_eval, s.eval_id),
        ] {
            if let Some(v) = v {
                d.add_text(field, v);
            }
        }
        Ok((key, d))
    }

    pub(crate) fn score_from_doc(&self, d: &TantivyDocument) -> Score {
        let s = |f: Field| d.get_first(f).and_then(|v| v.as_str()).map(str::to_owned);
        Score {
            trace_id: s(self.trace_id).unwrap_or_default(),
            span_id: s(self.sc_span_id),
            session_id: s(self.sc_session),
            name: s(self.sc_name).unwrap_or_default(),
            value: d.get_first(self.sc_value).and_then(|v| v.as_f64()).unwrap_or_default(),
            label: s(self.sc_label),
            source: s(self.sc_source),
            comment: s(self.sc_comment),
            score_type: match s(self.sc_type).as_deref() {
                Some("number") => Some(ScoreType::Number),
                Some("boolean") => Some(ScoreType::Boolean),
                Some(ScoreType::CATEGORY) => Some(ScoreType::Category),
                _ => None,
            },
            author_id: s(self.sc_author),
            eval_id: s(self.sc_eval),
            at: d.get_first(self.sc_at).and_then(|v| v.as_i64()).unwrap_or_default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn json(s: &str) -> Result<Score> {
        serde_json::from_str::<Score>(s).map_err(|e| Error::InvalidSpan(e.to_string()))?.normalized()
    }

    /// The rules of `Score::normalized`, through the JSON shape that every door uses.
    #[test]
    fn types_and_targets() {
        // An old score: a trace, a value, no type. It is written back as it came: no new key in the JSON.
        let old = json(r#"{"traceId": "t", "name": "q", "value": 0.5, "at": 1}"#).unwrap();
        assert_eq!((old.score_type, old.value), (None, 0.5));
        assert_eq!(serde_json::to_string(&old).unwrap(), r#"{"traceId":"t","spanId":null,"name":"q","value":0.5,"label":null,"source":null,"comment":null,"at":1}"#);
        // A label and no value (left out, or null): a category, stored with the value 0.
        for s in [r#"{"traceId": "t", "name": "q", "label": "toxic", "at": 1}"#, r#"{"traceId": "t", "name": "q", "label": "toxic", "value": null, "type": "category", "at": 1}"#] {
            let c = json(s).unwrap();
            assert_eq!((c.score_type, c.value), (Some(ScoreType::Category), 0.0), "{s}");
            // normalized twice is normalized once, and the JSON reads back the same (the write log)
            let back: Score = serde_json::from_str(&serde_json::to_string(&c).unwrap()).unwrap();
            assert_eq!(back.clone().normalized().unwrap(), c);
            assert_eq!(back, c);
        }
        // A session score has no trace id in its JSON.
        let s = json(r#"{"sessionId": "s1", "name": "resolved", "value": 1, "type": "boolean", "authorId": "ann", "evalId": "run-1", "at": 1}"#).unwrap();
        assert_eq!((s.trace_id.as_str(), s.session_id.as_deref(), s.score_type), ("", Some("s1"), Some(ScoreType::Boolean)));
        assert!(!serde_json::to_string(&s).unwrap().contains("traceId"));
        for (bad, why) in [
            (r#"{"name": "q", "value": 1, "at": 1}"#, "trace_id and name must not be empty"),
            (r#"{"traceId": "t", "name": "", "value": 1, "at": 1}"#, "score: trace_id and name must not be empty (trace \"t\")"),
            (r#"{"sessionId": "s", "name": "", "value": 1, "at": 1}"#, "name must not be empty"),
            (r#"{"traceId": "t", "sessionId": "s", "name": "q", "value": 1, "at": 1}"#, "not on both"),
            (r#"{"sessionId": "s", "spanId": "a", "name": "q", "value": 1, "at": 1}"#, "no span_id"),
            (r#"{"traceId": "t", "name": "q", "at": 1}"#, "finite number"),
            (r#"{"traceId": "t", "name": "q", "label": "x", "type": "number", "at": 1}"#, "finite number"),
            (r#"{"traceId": "t", "name": "q", "value": 0.5, "type": "boolean", "at": 1}"#, "0 or 1"),
            (r#"{"traceId": "t", "name": "q", "value": 2, "type": "boolean", "at": 1}"#, "0 or 1"),
            (r#"{"traceId": "t", "name": "q", "value": 1, "type": "category", "at": 1}"#, "needs a label"),
            (r#"{"traceId": "t", "name": "q", "value": 1, "type": "category", "label": "", "at": 1}"#, "needs a label"),
            (r#"{"traceId": "t", "name": "q", "value": 1, "authorId": "a\u001fb", "at": 1}"#, "U+001F"),
            (r#"{"traceId": "t", "name": "q", "value": 1, "type": "text", "at": 1}"#, "unknown variant"),
        ] {
            let e = json(bad).expect_err(bad).to_string();
            assert!(e.contains(why), "{bad}: {e}");
        }
        for ok in [r#"{"traceId": "t", "name": "q", "value": 0, "type": "boolean", "at": 1}"#, r#"{"traceId": "t", "name": "q", "value": -0.0, "type": "boolean", "at": 1}"#, r#"{"traceId": "t", "name": "q", "value": 7, "type": "category", "label": "x", "at": 1}"#] {
            json(ok).expect(ok);
        }
    }
}
