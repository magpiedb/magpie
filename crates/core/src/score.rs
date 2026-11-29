//! Scores: a number or a label on a trace or a span, added at any time (an eval result, human feedback).

use serde::{Deserialize, Serialize};
use tantivy::schema::{Field, Value as _};
use tantivy::{TantivyDocument, Term};

use crate::span::{Fields, DOC_SCORE};
use crate::{Error, Result};

/// JSON: unknown fields are refused. Stored in the write log in this shape (see `Span`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Score {
    pub trace_id: String,
    /// None = the score is on the whole trace.
    #[serde(default)]
    pub span_id: Option<String>,
    /// `helpfulness`, `hallucination`, ...
    pub name: String,
    pub value: f64,
    /// For scores that are a category (`pass`, `fail`).
    #[serde(default)]
    pub label: Option<String>,
    /// Who gave it: `human`, `eval:v2`, ... Scores with the same trace, span, name and source replace each other.
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub comment: Option<String>,
    /// Unix time, milliseconds.
    pub at: i64,
}

impl Score {
    pub fn new(trace_id: impl Into<String>, name: impl Into<String>, value: f64, at: i64) -> Score {
        Score { trace_id: trace_id.into(), span_id: None, name: name.into(), value, label: None, source: None, comment: None, at }
    }
}

impl Fields {
    /// The term that identifies a score: writing the same key again replaces the score.
    pub(crate) fn score_key(&self, s: &Score) -> Term {
        let sep = '\u{1f}';
        let key = format!(
            "{}{sep}{}{sep}{}{sep}{}",
            s.trace_id,
            s.span_id.as_deref().unwrap_or(""),
            s.name,
            s.source.as_deref().unwrap_or("")
        );
        Term::from_field_text(self.sc_key, &key)
    }

    pub(crate) fn score_to_doc(&self, mut s: Score) -> Result<(Term, TantivyDocument)> {
        // "" means "not set"; -0.0 is 0.0 (the index orders numbers by their bits, where -0.0 < 0.0).
        for v in [&mut s.span_id, &mut s.label, &mut s.source, &mut s.comment] {
            if v.as_deref() == Some("") {
                *v = None;
            }
        }
        s.value += 0.0;
        let sep = '\u{1f}'; // separates the parts of the key
        if [Some(&s.trace_id), s.span_id.as_ref(), Some(&s.name), s.source.as_ref()].into_iter().flatten().any(|p| p.contains(sep)) {
            return Err(Error::InvalidSpan(format!("score {:?} on trace {:?}: ids, name and source must not contain U+001F", s.name, s.trace_id)));
        }
        if s.trace_id.is_empty() || s.name.is_empty() {
            return Err(Error::InvalidSpan(format!("score: trace_id and name must not be empty (trace {:?})", s.trace_id)));
        }
        if !s.value.is_finite() {
            return Err(Error::InvalidSpan(format!("score {:?} on trace {:?}: value must be a finite number", s.name, s.trace_id)));
        }
        let key = self.score_key(&s);
        let mut d = TantivyDocument::default();
        d.add_u64(self.doc_type, DOC_SCORE);
        d.add_text(self.sc_key, key.value().as_str().unwrap_or_default());
        d.add_text(self.trace_id, s.trace_id);
        d.add_text(self.sc_name, s.name);
        d.add_f64(self.sc_value, s.value);
        d.add_i64(self.sc_at, s.at);
        for (field, v) in
            [(self.sc_span_id, s.span_id), (self.sc_label, s.label), (self.sc_source, s.source), (self.sc_comment, s.comment)]
        {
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
            name: s(self.sc_name).unwrap_or_default(),
            value: d.get_first(self.sc_value).and_then(|v| v.as_f64()).unwrap_or_default(),
            label: s(self.sc_label),
            source: s(self.sc_source),
            comment: s(self.sc_comment),
            at: d.get_first(self.sc_at).and_then(|v| v.as_i64()).unwrap_or_default(),
        }
    }
}
