//! The span type, the index schema, and the conversion between them.
//!
//! One schema for both indexes. Documents are told apart by `doc_type`: spans (written by the user, in the span
//! index), and in the traces index trace summaries (kept by the writer, see trace.rs), scores (score.rs), the
//! commit record, saved-sum rows (rollup.rs) and session rows (session.rs). Only `doc_type` and `trace_id` are
//! shared (and `kind`, `model` by spans and saved-sum rows). Every other field belongs to one kind, so a query on a
//! span field can never match a trace or score document.

use serde::{Deserialize, Serialize};
use tantivy::schema::{
    Field, IndexRecordOption, JsonObjectOptions, OwnedValue, Schema, TextFieldIndexing, TextOptions, Value as _, FAST, INDEXED,
    STORED,
};
use tantivy::TantivyDocument;

use crate::{tokenizer, Error, Result};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    #[default]
    Unset,
    Ok,
    Error,
}

/// One unit of work in an agent run: the agent run itself, a model call, a tool call.
///
/// JSON: unknown fields are refused, and `null` is the same as a missing field. The write log (wal.rs) stores spans
/// in this shape: a field that is removed or renamed makes old log records unreadable.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Span {
    pub trace_id: String,
    pub span_id: String,
    /// None = the root span of the trace.
    #[serde(default)]
    pub parent_span_id: Option<String>,
    #[serde(default, deserialize_with = "crate::null_default")]
    pub name: String,
    /// `agent_run`, `model_generation`, `tool_call`, ... Free text, exact match.
    pub kind: String,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub user_id: Option<String>,
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub service: Option<String>,
    #[serde(default)]
    pub environment: Option<String>,
    #[serde(default, deserialize_with = "crate::null_default")]
    pub tags: Vec<String>,
    /// Unix time, milliseconds.
    pub started_at: i64,
    /// None = the span is still running. Write the span again with `Store::upsert` when it ends.
    #[serde(default)]
    pub ended_at: Option<i64>,
    #[serde(default, deserialize_with = "crate::null_default")]
    pub input_tokens: u64,
    #[serde(default, deserialize_with = "crate::null_default")]
    pub output_tokens: u64,
    /// US dollars. Stored as whole nano-dollars, so values round to 9 decimals.
    #[serde(default)]
    pub cost: Option<f64>,
    #[serde(default, deserialize_with = "crate::null_default")]
    pub status: Status,
    /// Error message. A span counts as failed when `status` is `Error` or `error` is set.
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default, deserialize_with = "crate::null_default")]
    pub input: String,
    #[serde(default, deserialize_with = "crate::null_default")]
    pub output: String,
    /// A JSON object. Stored, and each leaf value can be filtered by exact match (`Filter::attributes`).
    #[serde(default)]
    pub attributes: Option<serde_json::Value>,
    /// A JSON array of span events (exceptions, logs). Stored, not indexed.
    #[serde(default)]
    pub events: Option<serde_json::Value>,
}

impl Span {
    pub fn new(trace_id: impl Into<String>, span_id: impl Into<String>, kind: impl Into<String>, started_at: i64) -> Span {
        Span {
            trace_id: trace_id.into(),
            span_id: span_id.into(),
            parent_span_id: None,
            name: String::new(),
            kind: kind.into(),
            model: None,
            user_id: None,
            session_id: None,
            service: None,
            environment: None,
            tags: Vec::new(),
            started_at,
            ended_at: None,
            input_tokens: 0,
            output_tokens: 0,
            cost: None,
            status: Status::Unset,
            error: None,
            input: String::new(),
            output: String::new(),
            attributes: None,
            events: None,
        }
    }

    /// An empty string in an optional field means "not set". OTel exporters send "" for a root span's parent.
    pub(crate) fn normalize(&mut self) {
        for v in [
            &mut self.parent_span_id,
            &mut self.model,
            &mut self.user_id,
            &mut self.session_id,
            &mut self.service,
            &mut self.environment,
            &mut self.error,
        ] {
            if v.as_deref() == Some("") {
                *v = None;
            }
        }
        self.tags.retain(|t| !t.is_empty());
    }

    pub fn has_error(&self) -> bool {
        self.status == Status::Error || self.error.is_some()
    }

    pub(crate) fn cost_nanos(&self) -> Option<u64> {
        self.cost.map(|c| (c * 1e9).round() as u64)
    }

    /// The checks `write` makes on a span: ids and kind set, end not before start, sums that fit, a valid cost,
    /// attributes an object, events an array. A batch with one bad span is refused whole; call this to find it first.
    pub fn validate(&self) -> Result<()> {
        let bad = |m: &str| Err(Error::InvalidSpan(format!("{m} (trace {:?}, span {:?})", self.trace_id, self.span_id)));
        if self.trace_id.is_empty() || self.span_id.is_empty() || self.kind.is_empty() {
            return bad("trace_id, span_id and kind must not be empty");
        }
        if self.ended_at.is_some_and(|e| e < self.started_at) {
            return bad("ended_at is before started_at");
        }
        if self.input_tokens.checked_add(self.output_tokens).is_none() {
            return bad("input_tokens + output_tokens does not fit in 64 bits");
        }
        // 1.8e10 dollars is the largest cost that fits in 64-bit nano-dollars.
        if self.cost.is_some_and(|c| !c.is_finite() || !(0.0..=1.8e10).contains(&c)) {
            return bad("cost must be a number from 0 to 1.8e10");
        }
        if self.attributes.as_ref().is_some_and(|a| !a.is_object() && !a.is_null()) {
            return bad("attributes must be a JSON object");
        }
        if self.events.as_ref().is_some_and(|e| !e.is_array() && !e.is_null()) {
            return bad("events must be a JSON array");
        }
        Ok(())
    }
}

/// JSON -> Tantivy value. Not Tantivy's own conversion: that one turns strings that look like dates into dates,
/// which changes the stored text and breaks exact match on it.
fn json_to_owned(v: serde_json::Value) -> OwnedValue {
    use serde_json::Value as J;
    match v {
        J::Null => OwnedValue::Null,
        J::Bool(b) => OwnedValue::Bool(b),
        J::Number(n) => match (n.as_i64(), n.as_u64()) {
            (Some(i), _) => OwnedValue::I64(i),
            (_, Some(u)) => OwnedValue::U64(u),
            _ => OwnedValue::F64(n.as_f64().unwrap_or(0.0)),
        },
        J::String(s) => OwnedValue::Str(s),
        J::Array(a) => OwnedValue::Array(a.into_iter().map(json_to_owned).collect()),
        J::Object(m) => OwnedValue::Object(m.into_iter().map(|(k, v)| (k, json_to_owned(v))).collect()),
    }
}

pub(crate) const DOC_SPAN: u64 = 0;
pub(crate) const DOC_TRACE: u64 = 1;
pub(crate) const DOC_SCORE: u64 = 2;
/// The commit record of the traces index: what its last commit changed (store.rs, crash between the two commits).
pub(crate) const DOC_COMMIT: u64 = 3;
/// A row of saved sums (rollup.rs).
pub(crate) const DOC_ROLLUP: u64 = 4;
/// A session row: the sums of the traces of one session (session.rs).
pub(crate) const DOC_SESSION: u64 = 5;

/// Field names. Kept in one place: queries, collectors and the schema must agree.
pub(crate) mod f {
    pub const DOC_TYPE: &str = "doc_type";
    pub const TRACE_ID: &str = "trace_id";
    /// A number per trace, given by the writer, on spans and summaries: joins compare numbers, not ids (query.rs).
    pub const TRACE_NUM: &str = "trace_num";
    // span
    pub const SPAN_ID: &str = "span_id";
    pub const PARENT_SPAN_ID: &str = "parent_span_id";
    pub const IS_ROOT: &str = "is_root";
    pub const NAME: &str = "name";
    pub const KIND: &str = "kind";
    pub const MODEL: &str = "model";
    pub const USER_ID: &str = "user_id";
    pub const SESSION_ID: &str = "session_id";
    pub const SERVICE: &str = "service";
    pub const ENVIRONMENT: &str = "environment";
    pub const TAGS: &str = "tags";
    pub const STARTED_AT: &str = "started_at";
    pub const ENDED_AT: &str = "ended_at";
    pub const DURATION_MS: &str = "duration_ms";
    pub const INPUT_TOKENS: &str = "input_tokens";
    pub const OUTPUT_TOKENS: &str = "output_tokens";
    pub const TOTAL_TOKENS: &str = "total_tokens";
    pub const COST_NANOS: &str = "cost_nanos";
    pub const STATUS: &str = "status";
    pub const HAS_ERROR: &str = "has_error";
    pub const ERROR: &str = "error";
    pub const INPUT: &str = "input";
    pub const OUTPUT: &str = "output";
    pub const ATTRIBUTES: &str = "attributes";
    pub const EVENTS: &str = "events";
    // trace summary
    pub const TR_ID: &str = "tr_id";
    pub const TR_STARTED_AT: &str = "tr_started_at";
    pub const TR_ENDED_AT: &str = "tr_ended_at";
    pub const TR_DURATION_MS: &str = "tr_duration_ms";
    pub const TR_ROOT_SPAN_ID: &str = "tr_root_span_id";
    pub const TR_NAME: &str = "tr_name";
    pub const TR_USER: &str = "tr_user";
    pub const TR_SESSION: &str = "tr_session";
    pub const TR_SPAN_COUNT: &str = "tr_span_count";
    pub const TR_ERROR_COUNT: &str = "tr_error_count";
    pub const TR_INPUT_TOKENS: &str = "tr_input_tokens";
    pub const TR_OUTPUT_TOKENS: &str = "tr_output_tokens";
    pub const TR_TOTAL_TOKENS: &str = "tr_total_tokens";
    pub const TR_COST_NANOS: &str = "tr_cost_nanos";
    pub const TR_HAS_ERROR: &str = "tr_has_error";
    pub const TR_FACTS: &str = "tr_facts";
    // score
    pub const SC_KEY: &str = "sc_key";
    pub const SC_SPAN_ID: &str = "sc_span_id";
    pub const SC_NAME: &str = "sc_name";
    pub const SC_VALUE: &str = "sc_value";
    pub const SC_LABEL: &str = "sc_label";
    pub const SC_SOURCE: &str = "sc_source";
    pub const SC_COMMENT: &str = "sc_comment";
    pub const SC_AT: &str = "sc_at";
    // commit record
    pub const CM_UNDO: &str = "cm_undo";
    // saved sums (rollup.rs); a row also has `kind` and `model`
    pub const RU_KEY: &str = "ru_key";
    pub const RU_HOUR: &str = "ru_hour";
    pub const RU_COUNT: &str = "ru_count";
    /// Failed spans (`Span::has_error`).
    pub const RU_ERRORS: &str = "ru_errors";
    pub const RU_IN_LO: &str = "ru_in_lo";
    pub const RU_IN_HI: &str = "ru_in_hi";
    pub const RU_OUT_LO: &str = "ru_out_lo";
    pub const RU_OUT_HI: &str = "ru_out_hi";
    pub const RU_COST_LO: &str = "ru_cost_lo";
    pub const RU_COST_HI: &str = "ru_cost_hi";
    pub const RU_DUR_LO: &str = "ru_dur_lo";
    pub const RU_DUR_HI: &str = "ru_dur_hi";
    // session row (session.rs)
    pub const SS_ID: &str = "ss_id";
    /// The user of its earliest trace that has one.
    pub const SS_USER: &str = "ss_user";
    pub const SS_STARTED_AT: &str = "ss_started_at";
    pub const SS_ENDED_AT: &str = "ss_ended_at";
    pub const SS_TRACE_COUNT: &str = "ss_trace_count";
    pub const SS_SPAN_COUNT: &str = "ss_span_count";
    pub const SS_ERROR_COUNT: &str = "ss_error_count";
    pub const SS_INPUT_TOKENS: &str = "ss_input_tokens";
    pub const SS_OUTPUT_TOKENS: &str = "ss_output_tokens";
    pub const SS_COST_NANOS: &str = "ss_cost_nanos";
    /// The first trace and its root span (the input preview), the last trace and its root span (the output preview).
    pub const SS_FIRST_TRACE: &str = "ss_first_trace";
    pub const SS_FIRST_SPAN: &str = "ss_first_span";
    pub const SS_LAST_TRACE: &str = "ss_last_trace";
    pub const SS_LAST_SPAN: &str = "ss_last_span";
}

/// Resolved fields, so hot paths do not look names up.
#[derive(Clone, Copy)]
pub(crate) struct Fields {
    pub doc_type: Field,
    pub trace_id: Field,
    pub trace_num: Field,
    pub span_id: Field,
    pub parent_span_id: Field,
    pub is_root: Field,
    pub name: Field,
    pub kind: Field,
    pub model: Field,
    pub user_id: Field,
    pub session_id: Field,
    pub service: Field,
    pub environment: Field,
    pub tags: Field,
    pub started_at: Field,
    pub ended_at: Field,
    pub duration_ms: Field,
    pub input_tokens: Field,
    pub output_tokens: Field,
    pub total_tokens: Field,
    pub cost_nanos: Field,
    pub status: Field,
    pub has_error: Field,
    pub error: Field,
    pub input: Field,
    pub output: Field,
    pub attributes: Field,
    pub events: Field,
    pub tr_id: Field,
    pub tr_started_at: Field,
    pub tr_ended_at: Field,
    pub tr_duration_ms: Field,
    pub tr_root_span_id: Field,
    pub tr_name: Field,
    pub tr_user: Field,
    pub tr_session: Field,
    pub tr_span_count: Field,
    pub tr_error_count: Field,
    pub tr_input_tokens: Field,
    pub tr_output_tokens: Field,
    pub tr_total_tokens: Field,
    pub tr_cost_nanos: Field,
    pub tr_has_error: Field,
    pub tr_facts: Field,
    pub sc_key: Field,
    pub sc_span_id: Field,
    pub sc_name: Field,
    pub sc_value: Field,
    pub sc_label: Field,
    pub sc_source: Field,
    pub sc_comment: Field,
    pub sc_at: Field,
    pub cm_undo: Field,
    pub ru_key: Field,
    pub ru_hour: Field,
    pub ru_count: Field,
    pub ru_errors: Field,
    /// (low, high) 64 bits of the sums of input tokens, output tokens, cost and duration.
    pub ru_sums: [(Field, Field); 4],
    pub ss_id: Field,
    pub ss_user: Field,
    pub ss_started_at: Field,
    pub ss_ended_at: Field,
    /// Traces, spans, failed spans, input tokens, output tokens, cost.
    pub ss_counts: [Field; 6],
    /// First trace, its root span, last trace, its root span.
    pub ss_ends: [Field; 4],
}

/// The schema. Changing it changes the file format: bump `SCHEMA_VERSION`.
pub(crate) fn schema() -> Schema {
    // One untokenized term, no fieldnorms (never scored).
    let raw = TextFieldIndexing::default().set_tokenizer("raw").set_fieldnorms(false).set_index_option(IndexRecordOption::Basic);
    let term_only = TextOptions::default().set_indexing_options(raw.clone());
    // + a column for sort, group and join
    let column = term_only.clone().set_fast("raw");
    // + the value in the document store
    let exact = column.clone().set_stored();
    // Full text with positions (phrases). No fieldnorms: results are never ranked by relevance.
    let text = TextOptions::default()
        .set_indexing_options(
            TextFieldIndexing::default()
                .set_tokenizer(tokenizer::NAME)
                .set_fieldnorms(false)
                .set_index_option(IndexRecordOption::WithFreqsAndPositions),
        )
        .set_stored();
    let stored = TextOptions::default().set_stored();

    let mut b = Schema::builder();
    b.add_u64_field(f::DOC_TYPE, INDEXED | FAST);
    b.add_text_field(f::TRACE_ID, exact.clone());
    b.add_u64_field(f::TRACE_NUM, FAST);

    b.add_text_field(f::SPAN_ID, exact.clone());
    b.add_text_field(f::PARENT_SPAN_ID, term_only.clone().set_stored());
    b.add_bool_field(f::IS_ROOT, INDEXED | FAST);
    for name in [f::NAME, f::KIND, f::MODEL, f::USER_ID, f::SESSION_ID, f::SERVICE, f::ENVIRONMENT, f::TAGS] {
        b.add_text_field(name, exact.clone());
    }
    b.add_i64_field(f::STARTED_AT, INDEXED | FAST | STORED);
    b.add_i64_field(f::ENDED_AT, FAST | STORED);
    b.add_u64_field(f::DURATION_MS, FAST);
    b.add_u64_field(f::INPUT_TOKENS, FAST | STORED);
    b.add_u64_field(f::OUTPUT_TOKENS, FAST | STORED);
    b.add_u64_field(f::TOTAL_TOKENS, FAST); // derived at write time (D3): sums and sorts need one column
    b.add_u64_field(f::COST_NANOS, FAST | STORED);
    b.add_text_field(f::STATUS, stored.clone());
    b.add_bool_field(f::HAS_ERROR, INDEXED | FAST);
    b.add_text_field(f::ERROR, text.clone());
    b.add_text_field(f::INPUT, text.clone());
    b.add_text_field(f::OUTPUT, text);
    // Dots in keys are path separators: OpenTelemetry's flat `{"gen_ai.request.model": ..}` and the nested
    // `{"gen_ai": {"request": {"model": ..}}}` are both found with the path `gen_ai.request.model`.
    b.add_json_field(f::ATTRIBUTES, JsonObjectOptions::default().set_stored().set_indexing_options(raw).set_expand_dots_enabled());
    b.add_text_field(f::EVENTS, stored.clone());

    b.add_text_field(f::TR_ID, term_only.clone());
    b.add_i64_field(f::TR_STARTED_AT, INDEXED | FAST);
    b.add_i64_field(f::TR_ENDED_AT, FAST);
    b.add_u64_field(f::TR_DURATION_MS, FAST);
    for name in [f::TR_ROOT_SPAN_ID, f::TR_NAME, f::TR_USER, f::TR_SESSION] {
        b.add_text_field(name, column.clone());
    }
    for name in
        [f::TR_SPAN_COUNT, f::TR_ERROR_COUNT, f::TR_INPUT_TOKENS, f::TR_OUTPUT_TOKENS, f::TR_TOTAL_TOKENS, f::TR_COST_NANOS]
    {
        b.add_u64_field(name, FAST);
    }
    b.add_bool_field(f::TR_HAS_ERROR, INDEXED);
    b.add_text_field(f::TR_FACTS, term_only.clone());

    b.add_text_field(f::SC_KEY, term_only.clone());
    b.add_text_field(f::SC_SPAN_ID, exact.clone());
    b.add_text_field(f::SC_NAME, exact.clone());
    b.add_f64_field(f::SC_VALUE, INDEXED | FAST | STORED);
    b.add_text_field(f::SC_LABEL, exact.clone());
    b.add_text_field(f::SC_SOURCE, exact);
    b.add_text_field(f::SC_COMMENT, stored.clone());
    b.add_i64_field(f::SC_AT, FAST | STORED);
    b.add_text_field(f::CM_UNDO, stored);
    b.add_text_field(f::RU_KEY, term_only.clone());
    b.add_i64_field(f::RU_HOUR, INDEXED | FAST);
    for name in [f::RU_COUNT, f::RU_ERRORS, f::RU_IN_LO, f::RU_IN_HI, f::RU_OUT_LO, f::RU_OUT_HI, f::RU_COST_LO, f::RU_COST_HI, f::RU_DUR_LO, f::RU_DUR_HI] {
        b.add_u64_field(name, FAST);
    }
    for name in [f::SS_ID, f::SS_USER, f::SS_FIRST_TRACE, f::SS_FIRST_SPAN, f::SS_LAST_TRACE, f::SS_LAST_SPAN] {
        b.add_text_field(name, column.clone());
    }
    b.add_i64_field(f::SS_STARTED_AT, INDEXED | FAST);
    b.add_i64_field(f::SS_ENDED_AT, FAST);
    for name in [f::SS_TRACE_COUNT, f::SS_SPAN_COUNT, f::SS_ERROR_COUNT, f::SS_INPUT_TOKENS, f::SS_OUTPUT_TOKENS, f::SS_COST_NANOS] {
        b.add_u64_field(name, FAST);
    }
    b.build()
}

/// 4: saved-sum rows have an error count (`ru_errors`). 5: session rows (`DOC_SESSION`, `ss_*`).
pub(crate) const SCHEMA_VERSION: u32 = 5;

impl Fields {
    pub fn new(s: &Schema) -> Result<Fields> {
        let g = |n: &str| {
            s.get_field(n).map_err(|_| Error::Io(std::io::Error::other(format!("store schema has no field {n:?}: not a magpie store of this version"))))
        };
        Ok(Fields {
            doc_type: g(f::DOC_TYPE)?,
            trace_id: g(f::TRACE_ID)?,
            trace_num: g(f::TRACE_NUM)?,
            span_id: g(f::SPAN_ID)?,
            parent_span_id: g(f::PARENT_SPAN_ID)?,
            is_root: g(f::IS_ROOT)?,
            name: g(f::NAME)?,
            kind: g(f::KIND)?,
            model: g(f::MODEL)?,
            user_id: g(f::USER_ID)?,
            session_id: g(f::SESSION_ID)?,
            service: g(f::SERVICE)?,
            environment: g(f::ENVIRONMENT)?,
            tags: g(f::TAGS)?,
            started_at: g(f::STARTED_AT)?,
            ended_at: g(f::ENDED_AT)?,
            duration_ms: g(f::DURATION_MS)?,
            input_tokens: g(f::INPUT_TOKENS)?,
            output_tokens: g(f::OUTPUT_TOKENS)?,
            total_tokens: g(f::TOTAL_TOKENS)?,
            cost_nanos: g(f::COST_NANOS)?,
            status: g(f::STATUS)?,
            has_error: g(f::HAS_ERROR)?,
            error: g(f::ERROR)?,
            input: g(f::INPUT)?,
            output: g(f::OUTPUT)?,
            attributes: g(f::ATTRIBUTES)?,
            events: g(f::EVENTS)?,
            tr_id: g(f::TR_ID)?,
            tr_started_at: g(f::TR_STARTED_AT)?,
            tr_ended_at: g(f::TR_ENDED_AT)?,
            tr_duration_ms: g(f::TR_DURATION_MS)?,
            tr_root_span_id: g(f::TR_ROOT_SPAN_ID)?,
            tr_name: g(f::TR_NAME)?,
            tr_user: g(f::TR_USER)?,
            tr_session: g(f::TR_SESSION)?,
            tr_span_count: g(f::TR_SPAN_COUNT)?,
            tr_error_count: g(f::TR_ERROR_COUNT)?,
            tr_input_tokens: g(f::TR_INPUT_TOKENS)?,
            tr_output_tokens: g(f::TR_OUTPUT_TOKENS)?,
            tr_total_tokens: g(f::TR_TOTAL_TOKENS)?,
            tr_cost_nanos: g(f::TR_COST_NANOS)?,
            tr_has_error: g(f::TR_HAS_ERROR)?,
            tr_facts: g(f::TR_FACTS)?,
            sc_key: g(f::SC_KEY)?,
            sc_span_id: g(f::SC_SPAN_ID)?,
            sc_name: g(f::SC_NAME)?,
            sc_value: g(f::SC_VALUE)?,
            sc_label: g(f::SC_LABEL)?,
            sc_source: g(f::SC_SOURCE)?,
            sc_comment: g(f::SC_COMMENT)?,
            sc_at: g(f::SC_AT)?,
            cm_undo: g(f::CM_UNDO)?,
            ru_key: g(f::RU_KEY)?,
            ru_hour: g(f::RU_HOUR)?,
            ru_count: g(f::RU_COUNT)?,
            ru_errors: g(f::RU_ERRORS)?,
            ru_sums: [
                (g(f::RU_IN_LO)?, g(f::RU_IN_HI)?),
                (g(f::RU_OUT_LO)?, g(f::RU_OUT_HI)?),
                (g(f::RU_COST_LO)?, g(f::RU_COST_HI)?),
                (g(f::RU_DUR_LO)?, g(f::RU_DUR_HI)?),
            ],
            ss_id: g(f::SS_ID)?,
            ss_user: g(f::SS_USER)?,
            ss_started_at: g(f::SS_STARTED_AT)?,
            ss_ended_at: g(f::SS_ENDED_AT)?,
            ss_counts: [
                g(f::SS_TRACE_COUNT)?,
                g(f::SS_SPAN_COUNT)?,
                g(f::SS_ERROR_COUNT)?,
                g(f::SS_INPUT_TOKENS)?,
                g(f::SS_OUTPUT_TOKENS)?,
                g(f::SS_COST_NANOS)?,
            ],
            ss_ends: [g(f::SS_FIRST_TRACE)?, g(f::SS_FIRST_SPAN)?, g(f::SS_LAST_TRACE)?, g(f::SS_LAST_SPAN)?],
        })
    }

    /// `s` must be normalized (`Span::normalize`).
    pub fn to_doc(&self, s: Span) -> Result<TantivyDocument> {
        s.validate()?;
        let mut d = TantivyDocument::default();
        d.add_u64(self.doc_type, DOC_SPAN);
        d.add_bool(self.has_error, s.has_error());
        if let Some(c) = s.cost_nanos() {
            d.add_u64(self.cost_nanos, c);
        }
        d.add_text(self.trace_id, s.trace_id);
        d.add_text(self.span_id, s.span_id);
        d.add_bool(self.is_root, s.parent_span_id.is_none());
        if let Some(p) = s.parent_span_id {
            d.add_text(self.parent_span_id, p);
        }
        // An empty name is "no name": absent, so it is not a group of its own.
        if !s.name.is_empty() {
            d.add_text(self.name, s.name);
        }
        d.add_text(self.kind, s.kind);
        for (field, v) in [
            (self.model, s.model),
            (self.user_id, s.user_id),
            (self.session_id, s.session_id),
            (self.service, s.service),
            (self.environment, s.environment),
        ] {
            if let Some(v) = v {
                d.add_text(field, v);
            }
        }
        for t in s.tags {
            d.add_text(self.tags, t);
        }
        d.add_i64(self.started_at, s.started_at);
        if let Some(e) = s.ended_at {
            d.add_i64(self.ended_at, e);
            d.add_u64(self.duration_ms, e.abs_diff(s.started_at)); // e >= started_at (validated), exact for any i64
        }
        d.add_u64(self.input_tokens, s.input_tokens);
        d.add_u64(self.output_tokens, s.output_tokens);
        d.add_u64(self.total_tokens, s.input_tokens + s.output_tokens); // no overflow: validated
        match s.status {
            Status::Unset => {}
            Status::Ok => d.add_text(self.status, "ok"),
            Status::Error => d.add_text(self.status, "error"),
        }
        if let Some(e) = s.error {
            d.add_text(self.error, e);
        }
        d.add_text(self.input, s.input);
        d.add_text(self.output, s.output);
        if let Some(serde_json::Value::Object(m)) = s.attributes {
            d.add_object(self.attributes, m.into_iter().map(|(k, v)| (k, json_to_owned(v))).collect());
        }
        if let Some(e @ serde_json::Value::Array(_)) = s.events {
            d.add_text(self.events, e.to_string());
        }
        Ok(d)
    }

    pub fn from_doc(&self, d: &TantivyDocument) -> Span {
        let s = |f: Field| d.get_first(f).and_then(|v| v.as_str()).map(str::to_owned);
        let i = |f: Field| d.get_first(f).and_then(|v| v.as_i64());
        let u = |f: Field| d.get_first(f).and_then(|v| v.as_u64());
        Span {
            trace_id: s(self.trace_id).unwrap_or_default(),
            span_id: s(self.span_id).unwrap_or_default(),
            parent_span_id: s(self.parent_span_id),
            name: s(self.name).unwrap_or_default(),
            kind: s(self.kind).unwrap_or_default(),
            model: s(self.model),
            user_id: s(self.user_id),
            session_id: s(self.session_id),
            service: s(self.service),
            environment: s(self.environment),
            tags: d.get_all(self.tags).filter_map(|v| v.as_str().map(str::to_owned)).collect(),
            started_at: i(self.started_at).unwrap_or_default(),
            ended_at: i(self.ended_at),
            input_tokens: u(self.input_tokens).unwrap_or_default(),
            output_tokens: u(self.output_tokens).unwrap_or_default(),
            cost: u(self.cost_nanos).map(|n| n as f64 / 1e9),
            status: match s(self.status).as_deref() {
                Some("ok") => Status::Ok,
                Some("error") => Status::Error,
                _ => Status::Unset,
            },
            error: s(self.error),
            input: s(self.input).unwrap_or_default(),
            output: s(self.output).unwrap_or_default(),
            attributes: d.get_first(self.attributes).map(|v| serde_json::to_value(OwnedValue::from(v)).unwrap_or_default()),
            events: s(self.events).and_then(|e| serde_json::from_str(&e).ok()),
        }
    }
}
