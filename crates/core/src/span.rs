//! The span type, the index schema, and the conversion between them.
//!
//! One schema for both indexes. Documents are told apart by `doc_type`: spans (written by the user, in the span
//! index), and in the traces index trace summaries (kept by the writer, see trace.rs), scores (score.rs), the
//! commit record, saved-sum rows (rollup.rs) and session rows (session.rs). Only `doc_type` and `trace_id` are
//! shared (and `kind`, `model` by spans and saved-sum rows). Every other field belongs to one kind, so a query on a
//! span field can never match a trace or score document.

use serde::{Deserialize, Serialize};
use tantivy::schema::{
    Field, IndexRecordOption, JsonObjectOptions, NumericOptions, OwnedValue, Schema, SchemaBuilder, TextFieldIndexing, TextOptions, Value as _, FAST,
    STORED,
};
use tantivy::TantivyDocument;

use crate::cut;
use crate::seen::Marks;
use crate::plan::{CutText, Planned};
use crate::prices::Prices;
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
    #[serde(default, deserialize_with = "crate::json::optional")]
    pub attributes: Option<serde_json::Value>,
    /// A JSON array of span events (exceptions, logs). Stored, not indexed.
    #[serde(default, deserialize_with = "crate::json::optional")]
    pub events: Option<serde_json::Value>,
    // The fields below are left out of the JSON when they are 0 or not set, so a span without them has the same
    // JSON (write log, export lines) as before they were added.
    /// Input tokens that the provider read from its cache. A part of `input_tokens`, never added to it:
    /// `input_tokens` counts every input token, the cached ones too (the rule of the OpenTelemetry GenAI
    /// conventions). Anthropic reports its input tokens WITHOUT the cached ones: add the three counts for
    /// `input_tokens`. A span with more cached tokens than input tokens is refused.
    #[serde(default, deserialize_with = "crate::null_default", skip_serializing_if = "is_zero")]
    pub cache_read_tokens: u64,
    /// Input tokens that the provider wrote to its cache. A part of `input_tokens`, like `cache_read_tokens`.
    #[serde(default, deserialize_with = "crate::null_default", skip_serializing_if = "is_zero")]
    pub cache_write_tokens: u64,
    /// Output tokens that the model used to reason (thinking). A part of `output_tokens`, never added to it.
    /// Google reports its output tokens WITHOUT the thinking tokens: add the two counts for `output_tokens`.
    #[serde(default, deserialize_with = "crate::null_default", skip_serializing_if = "is_zero")]
    pub reasoning_tokens: u64,
    /// Time to first token: milliseconds from `started_at` to the first piece of the answer. None: not known (a
    /// call that did not stream, a span that is not a model call).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time_to_first_token_ms: Option<u64>,
    /// The part of `cost` that is for the input tokens (cached ones too), US dollars, kept as whole nano-dollars.
    /// `cost` stays the total. When `cost` is not given and a part is, `cost` is the sum of the parts. The store
    /// does not check that given parts add up to a given `cost`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_cost: Option<f64>,
    /// The part of `cost` that is for the output tokens (reasoning too).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_cost: Option<f64>,
    /// The cost was computed from a price table (`Options::prices`, at write time), not reported with the span.
    #[serde(default, deserialize_with = "crate::null_default", skip_serializing_if = "is_false")]
    pub cost_computed: bool,
}

pub(crate) fn is_zero(n: &u64) -> bool {
    *n == 0
}

pub(crate) fn is_false(b: &bool) -> bool {
    !*b
}

/// The largest cost of a span, in dollars: the largest round number whose nano-dollars fit 64 bits.
const MAX_COST: f64 = 1.8e10;

/// Dollars -> whole nano-dollars, as the store keeps a cost.
pub(crate) fn nanos(dollars: f64) -> u64 {
    (dollars * 1e9).round() as u64
}

/// The cost in dollars that `nanos` turns back into exactly `n` nano-dollars. `n / 1e9` does that up to about 2
/// million dollars (2^51 nano-dollars). Above, the product `cost * 1e9` can round to the number next to it (found
/// for 5% of such values), so the numbers next to the quotient are tried.
pub(crate) fn dollars(n: u64) -> f64 {
    let back = |c: f64| nanos(c) == n;
    let c = n as f64 / 1e9;
    if back(c) {
        return c;
    }
    let (mut down, mut up) = (c, c);
    for _ in 0..4 {
        (down, up) = (down.next_down(), up.next_up());
        if back(down) {
            return down;
        }
        if back(up) {
            return up;
        }
    }
    c // not reached for a value that `nanos` made (the test in export.rs)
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
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            reasoning_tokens: 0,
            time_to_first_token_ms: None,
            input_cost: None,
            output_cost: None,
            cost_computed: false,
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
        // JSON `null` is "not set". The write log has one form for both (`null`), and a record reads back as
        // None: so the span that the writer gets is the span that its log record holds, value for value (the
        // read-back of ANU-72 compares them). The document is the same for both (`to_doc`).
        for v in [&mut self.attributes, &mut self.events] {
            if v.as_ref().is_some_and(serde_json::Value::is_null) {
                *v = None;
            }
        }
    }

    pub fn has_error(&self) -> bool {
        self.status == Status::Error || self.error.is_some()
    }

    pub(crate) fn cost_nanos(&self) -> Option<u64> {
        self.cost.map(nanos)
    }

    /// The cost of a span at write time, before it goes into the write log (so the log and the index hold the
    /// result, and a later change of the price table changes no stored span):
    /// - No cost and no part of it, and the price table has the model: the two parts come from the table
    ///   (`Prices::cost`, whole nano-dollars) and `cost_computed` is set.
    /// - No `cost` and a part of it: `cost` is the sum of the parts, in whole nano-dollars.
    ///
    /// A cost is kept in dollars as a 64-bit float (`nano-dollars / 1e9`): it is exact to the nano-dollar up to
    /// about 2 million dollars for one span (2^51 nano-dollars), and can be a few nano-dollars off above that. A
    /// computed cost above the largest cost a span can have (1.8e10 dollars) is not kept: the span has no cost.
    pub(crate) fn settle_cost(&mut self, prices: Option<&Prices>) {
        let dollars = |n: u64| n as f64 / 1e9;
        let total = |a: Option<f64>, b: Option<f64>| dollars(a.map_or(0, nanos).saturating_add(b.map_or(0, nanos)));
        if self.cost.is_none() && self.input_cost.is_none() && self.output_cost.is_none() {
            let Some((input, output)) = prices.and_then(|p| p.cost(self)) else { return };
            let (input, output) = (Some(dollars(input)), Some(dollars(output)));
            if total(input, output) > MAX_COST {
                return;
            }
            (self.input_cost, self.output_cost, self.cost_computed) = (input, output, true);
        }
        if self.cost.is_none() && (self.input_cost.is_some() || self.output_cost.is_some()) {
            // A sum above the largest cost: `validate` refuses the span.
            self.cost = Some(total(self.input_cost, self.output_cost));
        }
    }

    /// The checks `write` makes on a span: ids and kind set, end not before start, sums that fit, a valid cost,
    /// attributes an object, events an array. A batch with one bad span is refused whole; call this to find it first.
    ///
    /// Also: `attributes` and `events` nested at most `MAX_JSON_DEPTH` (64) levels deep, and a trace id and a span id of at
    /// most 65,530 bytes.
    pub fn validate(&self) -> Result<()> {
        self.rules()?;
        self.check_ids()?;
        self.check_depth()
    }

    /// The rule of the two ids of a span that comes in: at most `MAX_ID` bytes. `Store::add` asks it before the log record
    /// is made. NOT asked when a record of the write log is applied again, as `check_depth`: an older build took such ids,
    /// and its store must open.
    pub(crate) fn check_ids(&self) -> Result<()> {
        let start = |id: &str| id.chars().take(64).collect::<String>();
        for (name, id) in [("trace_id", &self.trace_id), ("span_id", &self.span_id)] {
            if id.len() > MAX_ID {
                return Err(Error::InvalidSpan(format!("{name} is longer than {MAX_ID} bytes (trace {:?}, span {:?})", start(&self.trace_id), start(&self.span_id))));
            }
        }
        Ok(())
    }

    /// The depth rule of a span that comes in (`json::MAX_JSON_DEPTH`). `Store::add` asks it before the log
    /// record is made. NOT asked when a record of the write log is applied again (`rules` is what `to_doc` asks):
    /// a record of an older build can hold a deeper value, and a store must open with it.
    pub(crate) fn check_depth(&self) -> Result<()> {
        for (name, value) in [("attributes", &self.attributes), ("events", &self.events)] {
            if value.as_ref().is_some_and(|v| crate::json::deeper_than(v, crate::json::MAX_JSON_DEPTH)) {
                return Err(Error::InvalidSpan(format!(
                    "{name} is nested deeper than {} levels (a list or an object inside another is one level) (trace {:?}, span {:?})",
                    crate::json::MAX_JSON_DEPTH,
                    self.trace_id,
                    self.span_id
                )));
            }
        }
        Ok(())
    }

    /// The checks of `validate` but the depth rule: what every span of the store holds, also one that an older
    /// build accepted.
    pub(crate) fn rules(&self) -> Result<()> {
        let bad = |m: &str| Err(Error::InvalidSpan(format!("{m} (trace {:?}, span {:?})", self.trace_id, self.span_id)));
        if self.trace_id.is_empty() || self.span_id.is_empty() || self.kind.is_empty() {
            return bad("trace_id, span_id and kind must not be empty");
        }
        if self.ended_at.is_some_and(|e| e < self.started_at) {
            return bad("ended_at is before started_at");
        }
        // The test switch of a build whose rules refuse what an older build took (docs/DESIGN-UPGRADE.md B2).
        if self.kind == crate::store::testing::RULES_CHANGE_KIND && crate::store::testing::RULES_CHANGE.load(std::sync::atomic::Ordering::Relaxed) {
            return bad("testing::RULES_CHANGE: the rules of this build refuse this kind");
        }
        if self.input_tokens.checked_add(self.output_tokens).is_none() {
            return bad("input_tokens + output_tokens does not fit in 64 bits");
        }
        // A part cannot be more than the whole. This is what keeps a sum from counting tokens twice: a sender
        // that reports cached tokens next to the input tokens (and not inside them) is told so here.
        if self.cache_read_tokens.checked_add(self.cache_write_tokens).is_none_or(|c| c > self.input_tokens) {
            return bad("cache_read_tokens + cache_write_tokens is more than input_tokens: input_tokens counts every input token, the cached ones too");
        }
        if self.reasoning_tokens > self.output_tokens {
            return bad("reasoning_tokens is more than output_tokens: output_tokens counts every output token, the reasoning ones too");
        }
        for (name, c) in [("cost", self.cost), ("input_cost", self.input_cost), ("output_cost", self.output_cost)] {
            if c.is_some_and(|c| !c.is_finite() || !(0.0..=MAX_COST).contains(&c)) {
                return bad(&format!("{name} must be a number from 0 to 1.8e10"));
            }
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

/// The most bytes of a trace id or a span id. A longer one has no term in the index (Tantivy leaves the term out and says
/// nothing): an `upsert` or a delete would not find the stored span, and with pieces a text could lose its owner.
pub(crate) const MAX_ID: usize = tantivy::tokenizer::MAX_TOKEN_LEN;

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

/// A value inside the attributes: the length of a text or the bytes of a number, and its address (a little more than them).
const VALUE: usize = 16;
/// The length of a text in a document, at the most (its entry in the list of the values is counted apart).
const LEN: usize = 5;
/// The numbers of a document of a span, at the most, with the number of its trace.
const NUMBERS: usize = 16;

/// The bytes that the document of a span needs (a little more than them): it is made with this capacity. A document that
/// grows while its values come in is copied two or three times, and then holds up to two times its size: with the
/// documents of a bulk load in memory (bulk.rs), that is the memory of the load. `texts`: of the input and the output
/// that go into it.
fn doc_bytes(s: &Span, texts: usize, events: Option<&str>) -> usize {
    fn json(v: &serde_json::Value) -> usize {
        VALUE + match v {
            serde_json::Value::String(s) => s.len(),
            serde_json::Value::Array(a) => a.iter().map(json).sum(),
            serde_json::Value::Object(o) => o.iter().map(|(k, v)| VALUE + k.len() + json(v)).sum(),
            _ => 0,
        }
    }
    let words = [&s.parent_span_id, &s.model, &s.user_id, &s.session_id, &s.service, &s.environment, &s.error];
    let words: usize = words.into_iter().flatten().chain(&s.tags).chain([&s.trace_id, &s.span_id, &s.name, &s.kind]).map(|t| LEN + t.len()).sum();
    // "error", the input, the output and the events are texts too.
    NUMBERS * size_of::<u64>() + 4 * LEN + "error".len() + words + texts + s.attributes.as_ref().map_or(0, json) + events.map_or(0, str::len)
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
    /// The span has an input / an output (not empty). The writer finds the span that gives a trace its preview
    /// from these, with no read of a stored span (trace.rs `Running`).
    pub const HAS_INPUT: &str = "has_input";
    pub const HAS_OUTPUT: &str = "has_output";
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
    // The usage, time and cost fields of ANU-43, of spans, summaries (tr), saved-sum rows (ru) and session rows (ss).
    pub const CACHE_READ_TOKENS: &str = "cache_read_tokens";
    pub const CACHE_WRITE_TOKENS: &str = "cache_write_tokens";
    pub const REASONING_TOKENS: &str = "reasoning_tokens";
    /// Time to first token, ms after the start of the span.
    pub const FIRST_TOKEN_MS: &str = "first_token_ms";
    pub const INPUT_COST_NANOS: &str = "input_cost_nanos";
    pub const OUTPUT_COST_NANOS: &str = "output_cost_nanos";
    pub const COST_COMPUTED: &str = "cost_computed";
    pub const TR_CACHE_READ_TOKENS: &str = "tr_cache_read_tokens";
    pub const TR_CACHE_WRITE_TOKENS: &str = "tr_cache_write_tokens";
    pub const TR_REASONING_TOKENS: &str = "tr_reasoning_tokens";
    pub const TR_INPUT_COST_NANOS: &str = "tr_input_cost_nanos";
    pub const TR_OUTPUT_COST_NANOS: &str = "tr_output_cost_nanos";
    /// Ms from the start of the trace to its first token.
    pub const TR_FIRST_TOKEN_MS: &str = "tr_first_token_ms";
    /// (low, high) 64 bits of the sums that came after the first four, in the order of `rollup::values`.
    pub const RU_MORE: [(&str, &str); 6] = [
        ("ru_cache_read_lo", "ru_cache_read_hi"),
        ("ru_cache_write_lo", "ru_cache_write_hi"),
        ("ru_reasoning_lo", "ru_reasoning_hi"),
        ("ru_input_cost_lo", "ru_input_cost_hi"),
        ("ru_output_cost_lo", "ru_output_cost_hi"),
        ("ru_first_token_lo", "ru_first_token_hi"),
    ];
    pub const SS_MORE: [&str; 5] =
        ["ss_cache_read_tokens", "ss_cache_write_tokens", "ss_reasoning_tokens", "ss_input_cost_nanos", "ss_output_cost_nanos"];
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
    /// The previews of the trace: the first `KEPT_PREVIEW_CHARS` characters of its input and of its output. Stored only.
    pub const TR_INPUT: &str = "tr_input";
    pub const TR_OUTPUT: &str = "tr_output";
    /// The span that the input / the output comes from, when it is not the root span. Stored only.
    pub const TR_INPUT_FROM: &str = "tr_input_from";
    pub const TR_OUTPUT_FROM: &str = "tr_output_from";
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
    // Pieces (ANU-72, docs/DESIGN-PIECES.md 2.1), on span documents. The format has them from schema 10 on. The
    // writer of a store with `Options::pieces` fills them for a text that it cuts (change 3b-2, `plan.rs`): the own
    // runs and their ends always, the recipe, `r_piece`, W, the stitches and the stored preview only for a text with
    // a pointer.
    /// The numbers of the span's own pieces of the input / the output, as runs; for each own piece its end
    /// position and if a gap follows it; the recipe: all pieces of the text in order, as runs.
    pub const PIECE_COLUMNS: [&str; 6] = ["p_in", "p_out", "o_in", "o_out", "r_in", "r_out"];
    /// The bytes at the end of a cut text that hold no word.
    pub const PIECE_ENDS: [&str; 2] = ["r_in_end", "r_out_end"];
    /// One term for each piece of the span that another span holds (a pointer).
    pub const R_PIECE: &str = "r_piece";
    /// The words of the pointer pieces that the span's own text does not have.
    pub const PIECE_WORDS: [&str; 2] = ["w_in", "w_out"];
    // Schema 11 (docs/DESIGN-PIECES.md 2.1). Nothing writes these four yet (no pointers).
    /// The stitches of a text: the words of the 8 positions before and after a seam, with positions, not stored.
    /// One value, given as tokens: the stitch of slot `s` has the positions `s * 32 .. s * 32 + 31`.
    pub const PIECE_STITCHES: [&str; 2] = ["x_in", "x_out"];
    /// The first 200 characters of a text, when a pointer piece starts inside them. Stored only.
    pub const PIECE_PREVIEWS: [&str; 2] = ["pv_in", "pv_out"];
    /// The one field that the test format 15 adds, as the first of the schema (`before_pieces`): a number column.
    pub const X_NEXT: &str = "x_next";
    /// The tight pack (ANU-157, docs/pack-design.md section 4), in the test format 15 only: the pack that holds the two
    /// texts of the span, and the row in it. Columns with no terms, not stored. A span document has both or none.
    pub const PK_PACK: &str = "pk_pack";
    pub const PK_ROW: &str = "pk_row";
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
    /// The first trace (the input preview) and the last trace (the output preview).
    pub const SS_FIRST_TRACE: &str = "ss_first_trace";
    pub const SS_LAST_TRACE: &str = "ss_last_trace";
    // score, added with schema 8 (score.rs): the session it is on, its type, who gave it, the eval that made it
    pub const SC_SESSION: &str = "sc_session";
    pub const SC_TYPE: &str = "sc_type";
    pub const SC_AUTHOR: &str = "sc_author";
    pub const SC_EVAL: &str = "sc_eval";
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
    pub has_input: Field,
    pub has_output: Field,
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
    pub cache_read_tokens: Field,
    pub cache_write_tokens: Field,
    pub reasoning_tokens: Field,
    pub first_token_ms: Field,
    pub input_cost_nanos: Field,
    pub output_cost_nanos: Field,
    pub cost_computed: Field,
    /// Of a summary: cache read, cache write and reasoning tokens, input cost, output cost.
    pub tr_more: [Field; 5],
    pub tr_first_token_ms: Field,
    /// Saved sums after the first four (`ru_sums`), in the order of `rollup::values`.
    pub ru_more: [(Field, Field); 6],
    /// Of a session row, after `ss_counts`: cache read, cache write and reasoning tokens, input cost, output cost.
    pub ss_more: [Field; 5],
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
    /// Input, output.
    pub tr_texts: [Field; 2],
    /// The span id of the input's source, of the output's source.
    pub tr_from: [Field; 2],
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
    /// First trace, last trace.
    pub ss_ends: [Field; 2],
    pub sc_session: Field,
    pub sc_type: Field,
    pub sc_author: Field,
    pub sc_eval: Field,
    // Pieces, each for the input and for the output (`f::PIECE_COLUMNS`, `f::PIECE_ENDS`).
    /// The numbers of the span's own pieces, as runs (`cut::runs`).
    pub p: [Field; 2],
    /// For each own piece: `end position << 1 | gap`.
    pub o: [Field; 2],
    /// The recipe: the numbers of all pieces of the text in order, as runs.
    pub r: [Field; 2],
    /// The end bytes of a text that is cut.
    pub r_end: [Field; 2],
    /// The pointer terms (`r_piece`), the words fields (`w_in`, `w_out`), the stitches (`x_in`, `x_out`) and the
    /// stored previews (`pv_in`, `pv_out`). No writer fills them yet: `testing::pieces_of` reads them.
    pub r_piece: Field,
    pub w: [Field; 2],
    pub x: [Field; 2],
    pub pv: [Field; 2],
    /// The column of the test format 15 (`f::X_NEXT`). None: a schema of format 14 (every release build, and the
    /// source of an upgrade).
    pub x_next: Option<Field>,
    /// The two columns of a packed span (`f::PK_PACK`, `f::PK_ROW`). None: a schema with no packs (every release
    /// build, and the source of an upgrade): no document of such a store is packed, and nothing looks.
    pub pk: Option<[Field; 2]>,
}

/// The schema. Changing it changes the file format: bump `SCHEMA_VERSION`.
pub(crate) fn schema() -> Schema {
    let mut b = before_pieces();
    for name in f::PIECE_COLUMNS {
        b.add_u64_field(name, FAST); // a column with many values
    }
    for name in f::PIECE_ENDS {
        b.add_text_field(name, STORED);
    }
    // Terms only. The flag `INDEXED` would turn fieldnorms on (1 byte per document); `set_indexed()` does not.
    b.add_u64_field(f::R_PIECE, NumericOptions::default().set_indexed());
    // A list of words, each taken as it is (Tantivy's `whitespace` tokenizer): no positions, not stored.
    let words = TextFieldIndexing::default().set_tokenizer("whitespace").set_fieldnorms(false).set_index_option(IndexRecordOption::Basic);
    for name in f::PIECE_WORDS {
        b.add_text_field(name, TextOptions::default().set_indexing_options(words.clone()));
    }
    // Words with positions, no fieldnorms, not stored. Every value is given as tokens (`add_pre_tokenized_text`):
    // Tantivy takes their positions as they are, and never calls the tokenizer of the field (`raw`: a name that
    // every index has).
    let stitches = TextFieldIndexing::default().set_tokenizer("raw").set_fieldnorms(false).set_index_option(IndexRecordOption::WithFreqsAndPositions);
    for name in f::PIECE_STITCHES {
        b.add_text_field(name, TextOptions::default().set_indexing_options(stitches.clone()));
    }
    for name in f::PIECE_PREVIEWS {
        b.add_text_field(name, STORED);
    }
    b.build()
}

/// The schema without the fields of pieces (`f::PIECE_COLUMNS` and the five names after it), which come last.
fn before_pieces() -> SchemaBuilder {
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
    // Schema 12 (D210, F72): a number or bool field that a TERM query reads has its terms and no fieldnorms
    // (`INDEXED` would add 1 byte per document; no query of the store scores). A field that every query reads as a
    // range (`started_at`, `tr_started_at`, `ss_started_at`, `ru_hour`, `sc_value`) is a column with no terms:
    // Tantivy answers a `RangeQuery` on a fast field from the column (`range_query.rs`, `weight`).
    let terms = || NumericOptions::default().set_indexed();

    let mut b = Schema::builder();
    // The test format 15 (the test feature `test-next-format`; docs/DESIGN-UPGRADE.md B12, gate N): one more field,
    // a column with no terms and no fieldnorms. It is the FIRST field, so every field has another number than in
    // format 14: a read of an old store with the field numbers of this build, or of another store, gives a wrong
    // answer and fails a test.
    if crate::store::testing::next_format() {
        b.add_u64_field(f::X_NEXT, FAST);
        // The tight pack, gate 3 (docs/agent-pack-docs.md, D-pack-3-2): the two columns of a packed span exist in the
        // test format only. The real format step is gate 10.
        b.add_u64_field(f::PK_PACK, FAST);
        b.add_u64_field(f::PK_ROW, FAST);
    }
    b.add_u64_field(f::DOC_TYPE, terms() | FAST);
    b.add_text_field(f::TRACE_ID, exact.clone());
    b.add_u64_field(f::TRACE_NUM, FAST);

    b.add_text_field(f::SPAN_ID, exact.clone());
    // Schema 13 (D282, F80): stored only. No query reads it as a term: the export, `trace_spans`, `get_trace` and
    // `get_span` read the stored value; the root of a trace comes from `is_root`.
    b.add_text_field(f::PARENT_SPAN_ID, stored.clone());
    b.add_bool_field(f::IS_ROOT, terms() | FAST);
    b.add_bool_field(f::HAS_INPUT, FAST);
    b.add_bool_field(f::HAS_OUTPUT, FAST);
    for name in [f::NAME, f::KIND, f::MODEL, f::USER_ID, f::SESSION_ID, f::SERVICE, f::ENVIRONMENT, f::TAGS] {
        b.add_text_field(name, exact.clone());
    }
    b.add_i64_field(f::STARTED_AT, FAST | STORED);
    b.add_i64_field(f::ENDED_AT, FAST | STORED);
    b.add_u64_field(f::DURATION_MS, FAST);
    b.add_u64_field(f::INPUT_TOKENS, FAST | STORED);
    b.add_u64_field(f::OUTPUT_TOKENS, FAST | STORED);
    b.add_u64_field(f::TOTAL_TOKENS, FAST); // derived at write time (D3): sums and sorts need one column
    b.add_u64_field(f::COST_NANOS, FAST | STORED);
    b.add_text_field(f::STATUS, stored.clone());
    b.add_bool_field(f::HAS_ERROR, terms() | FAST);
    b.add_text_field(f::ERROR, text.clone());
    b.add_text_field(f::INPUT, text.clone());
    b.add_text_field(f::OUTPUT, text);
    // Dots in keys are path separators: OpenTelemetry's flat `{"gen_ai.request.model": ..}` and the nested
    // `{"gen_ai": {"request": {"model": ..}}}` are both found with the path `gen_ai.request.model`.
    b.add_json_field(f::ATTRIBUTES, JsonObjectOptions::default().set_stored().set_indexing_options(raw).set_expand_dots_enabled());
    b.add_text_field(f::EVENTS, stored.clone());
    // Written only when the span has the value (more than 0 for the counts), so a span without them costs nothing.
    for name in [f::CACHE_READ_TOKENS, f::CACHE_WRITE_TOKENS, f::REASONING_TOKENS, f::FIRST_TOKEN_MS, f::INPUT_COST_NANOS, f::OUTPUT_COST_NANOS] {
        b.add_u64_field(name, FAST | STORED);
    }
    b.add_bool_field(f::COST_COMPUTED, STORED);
    for name in [f::TR_CACHE_READ_TOKENS, f::TR_CACHE_WRITE_TOKENS, f::TR_REASONING_TOKENS, f::TR_INPUT_COST_NANOS, f::TR_OUTPUT_COST_NANOS, f::TR_FIRST_TOKEN_MS] {
        b.add_u64_field(name, FAST);
    }
    for name in f::RU_MORE.iter().flat_map(|(lo, hi)| [*lo, *hi]).chain(f::SS_MORE) {
        b.add_u64_field(name, FAST);
    }

    b.add_text_field(f::TR_ID, term_only.clone());
    b.add_i64_field(f::TR_STARTED_AT, FAST);
    b.add_i64_field(f::TR_ENDED_AT, FAST);
    b.add_u64_field(f::TR_DURATION_MS, FAST);
    // Schema 13 (D282, F80): a column only. The trace list, the `root` join and the sums of scores read the column;
    // no query reads it as a term.
    b.add_text_field(f::TR_ROOT_SPAN_ID, TextOptions::default().set_fast("raw"));
    for name in [f::TR_NAME, f::TR_USER, f::TR_SESSION] {
        b.add_text_field(name, column.clone());
    }
    for name in
        [f::TR_SPAN_COUNT, f::TR_ERROR_COUNT, f::TR_INPUT_TOKENS, f::TR_OUTPUT_TOKENS, f::TR_TOTAL_TOKENS, f::TR_COST_NANOS]
    {
        b.add_u64_field(name, FAST);
    }
    b.add_bool_field(f::TR_HAS_ERROR, terms());
    b.add_text_field(f::TR_FACTS, term_only.clone());
    for name in [f::TR_INPUT, f::TR_OUTPUT, f::TR_INPUT_FROM, f::TR_OUTPUT_FROM] {
        b.add_text_field(name, stored.clone());
    }

    b.add_text_field(f::SC_KEY, term_only.clone());
    b.add_text_field(f::SC_SPAN_ID, exact.clone());
    b.add_text_field(f::SC_NAME, exact.clone());
    b.add_f64_field(f::SC_VALUE, FAST | STORED);
    b.add_text_field(f::SC_LABEL, exact.clone());
    b.add_text_field(f::SC_SOURCE, exact.clone());
    b.add_text_field(f::SC_COMMENT, stored.clone());
    b.add_i64_field(f::SC_AT, FAST | STORED);
    b.add_text_field(f::CM_UNDO, stored);
    b.add_text_field(f::RU_KEY, term_only.clone());
    b.add_i64_field(f::RU_HOUR, FAST);
    for name in [f::RU_COUNT, f::RU_ERRORS, f::RU_IN_LO, f::RU_IN_HI, f::RU_OUT_LO, f::RU_OUT_HI, f::RU_COST_LO, f::RU_COST_HI, f::RU_DUR_LO, f::RU_DUR_HI] {
        b.add_u64_field(name, FAST);
    }
    for name in [f::SS_ID, f::SS_USER, f::SS_FIRST_TRACE, f::SS_LAST_TRACE] {
        b.add_text_field(name, column.clone());
    }
    b.add_i64_field(f::SS_STARTED_AT, FAST);
    b.add_i64_field(f::SS_ENDED_AT, FAST);
    for name in [f::SS_TRACE_COUNT, f::SS_SPAN_COUNT, f::SS_ERROR_COUNT, f::SS_INPUT_TOKENS, f::SS_OUTPUT_TOKENS, f::SS_COST_NANOS] {
        b.add_u64_field(name, FAST);
    }
    for name in [f::SC_SESSION, f::SC_TYPE, f::SC_AUTHOR, f::SC_EVAL] {
        b.add_text_field(name, exact.clone());
    }
    b
}

/// 4: saved-sum rows have an error count (`ru_errors`). 5: session rows (`DOC_SESSION`, `ss_*`). 6: the tokenizer (pairs, marks, case rules).
/// 7: cached and reasoning tokens, time to first token, input and output cost, on spans, summaries, saved sums and session rows.
/// 8: scores on a session, score types, author and eval id (`sc_session`, `sc_type`, `sc_author`, `sc_eval`).
/// 9: a summary keeps the previews of its trace (`tr_input`, `tr_output`, `tr_input_from`, `tr_output_from`); a span
/// says if it has an input and an output (`has_input`, `has_output`).
/// 10: the format of pieces (ANU-72, docs/DESIGN-PIECES.md section 2): the 11 fields of `f::PIECE_COLUMNS` and after;
/// the analyzer of the text fields is `tokenizer::field_analyzer` (an end mark after a last word that is too long);
/// a text that is empty has no value.
/// 11: the stitches and the stored previews of pieces (`f::PIECE_STITCHES`, `f::PIECE_PREVIEWS`: four fields, empty
/// in every store until a writer makes pointers); an empty value of a text field is a gap of 64 positions (4,096 in
/// schema 10; no store has one).
/// 12: no fieldnorms (the number and bool fields of terms: `doc_type`, `is_root`, `has_error`, `tr_has_error`), and
/// the five fields that only a range reads are columns with no terms (D210, F72).
/// 13: no word list for two id fields that no query reads as terms: `parent_span_id` is stored only,
/// `tr_root_span_id` a column only (D282, F80).
/// 14: the postings (`.idx`) and positions (`.pos`) files of both indexes are packed: blocks of 16 KiB, each zstd
/// level 1 or raw, with a checked table (packed.rs, D-s2-1). The schema is the schema of 13.
/// 15: ONLY in a build with the test feature `test-next-format` (no release has it): the column `x_next`, set for a
/// span with the attribute `NEXT_ATTRIBUTE`. The format that the tests of the upgrade in place upgrade to
/// (docs/DESIGN-UPGRADE.md B12, gate N).
pub(crate) const SCHEMA_VERSION: u32 = if cfg!(feature = "test-next-format") { 15 } else { 14 };

/// The attribute of a span for which the writer of the test format 15 sets the column `x_next` to 1.
pub(crate) const NEXT_ATTRIBUTE: &str = "magpie.test.next";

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
            has_input: g(f::HAS_INPUT)?,
            has_output: g(f::HAS_OUTPUT)?,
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
            cache_read_tokens: g(f::CACHE_READ_TOKENS)?,
            cache_write_tokens: g(f::CACHE_WRITE_TOKENS)?,
            reasoning_tokens: g(f::REASONING_TOKENS)?,
            first_token_ms: g(f::FIRST_TOKEN_MS)?,
            input_cost_nanos: g(f::INPUT_COST_NANOS)?,
            output_cost_nanos: g(f::OUTPUT_COST_NANOS)?,
            cost_computed: g(f::COST_COMPUTED)?,
            tr_more: [
                g(f::TR_CACHE_READ_TOKENS)?,
                g(f::TR_CACHE_WRITE_TOKENS)?,
                g(f::TR_REASONING_TOKENS)?,
                g(f::TR_INPUT_COST_NANOS)?,
                g(f::TR_OUTPUT_COST_NANOS)?,
            ],
            tr_first_token_ms: g(f::TR_FIRST_TOKEN_MS)?,
            ru_more: {
                let mut more = [(g(f::RU_COUNT)?, g(f::RU_COUNT)?); 6];
                for (m, (lo, hi)) in more.iter_mut().zip(f::RU_MORE) {
                    *m = (g(lo)?, g(hi)?);
                }
                more
            },
            ss_more: {
                let mut more = [g(f::SS_ID)?; 5];
                for (m, name) in more.iter_mut().zip(f::SS_MORE) {
                    *m = g(name)?;
                }
                more
            },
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
            tr_texts: [g(f::TR_INPUT)?, g(f::TR_OUTPUT)?],
            tr_from: [g(f::TR_INPUT_FROM)?, g(f::TR_OUTPUT_FROM)?],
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
            ss_ends: [g(f::SS_FIRST_TRACE)?, g(f::SS_LAST_TRACE)?],
            sc_session: g(f::SC_SESSION)?,
            sc_type: g(f::SC_TYPE)?,
            sc_author: g(f::SC_AUTHOR)?,
            sc_eval: g(f::SC_EVAL)?,
            p: [g(f::PIECE_COLUMNS[0])?, g(f::PIECE_COLUMNS[1])?],
            o: [g(f::PIECE_COLUMNS[2])?, g(f::PIECE_COLUMNS[3])?],
            r: [g(f::PIECE_COLUMNS[4])?, g(f::PIECE_COLUMNS[5])?],
            r_end: [g(f::PIECE_ENDS[0])?, g(f::PIECE_ENDS[1])?],
            r_piece: g(f::R_PIECE)?,
            w: [g(f::PIECE_WORDS[0])?, g(f::PIECE_WORDS[1])?],
            x: [g(f::PIECE_STITCHES[0])?, g(f::PIECE_STITCHES[1])?],
            pv: [g(f::PIECE_PREVIEWS[0])?, g(f::PIECE_PREVIEWS[1])?],
            x_next: s.get_field(f::X_NEXT).ok(),
            pk: s.get_field(f::PK_PACK).ok().zip(s.get_field(f::PK_ROW).ok()).map(|(pack, row)| [pack, row]),
        })
    }

    /// The document of a span, but for what only the writer thread knows: the number of its trace (`trace_num`)
    /// and the texts that it plans (the pointer writer, docs/DESIGN-PIECES.md 3.2, 3.5). `s` must be normalized
    /// (`Span::normalize`).
    ///
    /// `cut` (a store with `Options::pieces`): how its input and its output are cut (`Seen::cut`, on the caller's
    /// thread too). Such a text is NOT put into the document: it comes back as a `CutText`, and the writer thread puts
    /// it in (`put_texts`), planned with the table of its trace and hour, or whole. None: the text is one value.
    pub fn to_doc(&self, s: Span, cut: [Option<Marks>; 2]) -> Result<(TantivyDocument, [Option<Box<CutText>>; 2])> {
        s.rules()?; // not `validate`: this is also the way of a record that is applied again (`check_depth`)
        self.to_doc_as_it_is(s, cut)
    }

    /// `to_doc` with no question to `Span::rules`. ONLY for a span that comes out of a store (`Store::replay`, the
    /// rebuild of an upgrade in place, docs/DESIGN-UPGRADE.md B6): the build that wrote it accepted it, and it is
    /// carried as it is, also when the rules of this build would refuse it.
    pub(crate) fn to_doc_as_it_is(&self, s: Span, cut: [Option<Marks>; 2]) -> Result<(TantivyDocument, [Option<Box<CutText>>; 2])> {
        let events = match &s.events {
            Some(e @ serde_json::Value::Array(_)) => Some(e.to_string()),
            _ => None,
        };
        let texts = [&s.input, &s.output].iter().zip(&cut).filter(|(_, c)| c.is_none()).map(|(t, _)| t.len()).sum();
        let mut d = TantivyDocument::with_capacity(doc_bytes(&s, texts, events.as_deref()));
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
        // The parts of the two counts: never added to the total.
        for (field, n) in [(self.cache_read_tokens, s.cache_read_tokens), (self.cache_write_tokens, s.cache_write_tokens), (self.reasoning_tokens, s.reasoning_tokens)] {
            if n > 0 {
                d.add_u64(field, n);
            }
        }
        for (field, n) in [(self.first_token_ms, s.time_to_first_token_ms), (self.input_cost_nanos, s.input_cost.map(nanos)), (self.output_cost_nanos, s.output_cost.map(nanos))] {
            if let Some(n) = n {
                d.add_u64(field, n);
            }
        }
        if s.cost_computed {
            d.add_bool(self.cost_computed, true);
        }
        match s.status {
            Status::Unset => {}
            Status::Ok => d.add_text(self.status, "ok"),
            Status::Error => d.add_text(self.status, "error"),
        }
        if let Some(e) = s.error {
            d.add_text(self.error, e);
        }
        // A text that is empty has no value: an empty value is a gap between two runs of pieces
        // (`tokenizer::field_analyzer`), 64 positions long. `has_input` and `has_output` say what the span has.
        let mut cuts: [Option<Box<CutText>>; 2] = [None, None];
        for (i, ((has, field, text), marks)) in [(self.has_input, self.input, s.input), (self.has_output, self.output, s.output)].into_iter().zip(cut).enumerate() {
            d.add_bool(has, !text.is_empty());
            match marks {
                Some(Marks { pieces, end, ids, hash, .. }) => cuts[i] = Some(Box::new(CutText { text, pieces, end, ids, hash })),
                None if !text.is_empty() => d.add_text(field, text),
                None => {}
            }
        }
        if let (Some(x), Some(serde_json::Value::Object(m))) = (self.x_next, &s.attributes) {
            if m.contains_key(NEXT_ATTRIBUTE) {
                d.add_u64(x, 1);
            }
        }
        if let Some(serde_json::Value::Object(m)) = s.attributes {
            d.add_object(self.attributes, m.into_iter().map(|(k, v)| (k, json_to_owned(v))).collect());
        }
        if let Some(e) = events {
            d.add_text(self.events, e);
        }
        Ok((d, cuts))
    }

    /// The room of the document that `put_texts` makes of these, and of the number of the trace, which the writer thread
    /// adds: its bytes and its values. Asked BEFORE the document is made (`Bulk::room`), so it is an upper bound: the
    /// document is made with this room and never grows (`the_room_of_a_planned_document_is_enough`).
    pub(crate) fn texts_room(&self, d: &TantivyDocument, texts: &[Option<(&str, Option<&Planned>)>; 2]) -> (usize, usize) {
        // The room that `doc_bytes` gave to the data of `d` (the number of the trace is in it). Not what `d` holds: its list
        // of values is counted in `values`, and counted twice it made the groups of a load end early.
        let (mut bytes, mut values) = (d.data_room(), d.len() + 1);
        let mut put = |n: usize, b: usize| (values, bytes) = (values + n, bytes + b);
        for (text, plan) in texts.iter().flatten() {
            let Some(p) = plan else {
                put(1, LEN + text.len());
                continue;
            };
            // The own pieces and their gaps, the end bytes.
            put(p.values.len() + 1, (p.values.len() + 1) * LEN + p.values.iter().flatten().map(|(a, b)| b - a).sum::<usize>() + (text.len() - p.end));
            // The numbers: the own run, the ends, the recipe, the pointer pieces. A run of the recipe is one value.
            let runs = p.recipe.as_ref().map_or(0, |r| 1 + r.len() / 256 + r.windows(2).filter(|w| w[1] != w[0] + 1).count());
            let numbers = p.own.1 as usize / 256 + 1 + p.o.len() + runs + p.pointers.len();
            put(numbers, numbers * size_of::<u64>());
            for t in [&p.words, &p.preview].into_iter().flatten() {
                put(1, LEN + t.len());
            }
            if let Some(x) = &p.stitches {
                put(1, x.packed_bytes());
            }
        }
        (bytes, values)
    }

    /// The document without its input (`which` 0) or its output: the writer thread cuts the text after all (`put_texts`).
    pub(crate) fn without_text(&self, d: &TantivyDocument, which: usize) -> TantivyDocument {
        let mut out = TantivyDocument::with_room(d.data_room(), d.len() + 1);
        d.field_values().filter(|(field, _)| *field != [self.input, self.output][which]).for_each(|(field, value)| out.add_field_value(field, value));
        out
    }

    /// The document of `to_doc` with the texts that it left out (`CutText`), on the writer thread: each in the place
    /// where `to_doc` puts a text (right after `has_input` / `has_output`), whole (one value, as a store with no
    /// pieces writes it) or as its plan has it (the own pieces with their gaps, the end bytes), and the fields of
    /// pieces after every other value (`p`, `o`, `r`, `r_piece`, W, the stitches, the stored preview). `room`: what
    /// `texts_room` says of them.
    pub(crate) fn put_texts(&self, d: TantivyDocument, texts: [Option<(&str, Option<&Planned>)>; 2], room: (usize, usize)) -> TantivyDocument {
        let mut out = TantivyDocument::with_room(room.0, room.1);
        let made_with = out.held_bytes();
        let fields = [self.input, self.output];
        let put = |out: &mut TantivyDocument, which: usize| match texts[which] {
            None => {}
            Some((text, None)) => out.add_text(fields[which], text),
            Some((text, Some(p))) => {
                for v in &p.values {
                    match v {
                        Some((a, b)) => out.add_text(fields[which], &text[*a..*b]),
                        None => out.add_text(fields[which], ""),
                    }
                }
                if p.end < text.len() {
                    out.add_text(self.r_end[which], &text[p.end..]);
                }
            }
        };
        for (field, value) in d.field_values() {
            out.add_field_value(field, value);
            if field == self.has_input {
                put(&mut out, 0);
            } else if field == self.has_output {
                put(&mut out, 1);
            }
        }
        let mut pointers = std::collections::BTreeSet::new();
        for (which, t) in texts.iter().enumerate() {
            let Some((_, Some(p))) = t else { continue };
            for run in cut::runs(p.own.0..p.own.0 + p.own.1 as u64) {
                out.add_u64(self.p[which], run);
            }
            p.o.iter().for_each(|v| out.add_u64(self.o[which], *v));
            if let Some(recipe) = &p.recipe {
                let mut i = 0;
                while i < recipe.len() {
                    let mut j = i + 1;
                    while j < recipe.len() && recipe[j] == recipe[j - 1] + 1 {
                        j += 1;
                    }
                    cut::runs(recipe[i]..recipe[j - 1] + 1).for_each(|run| out.add_u64(self.r[which], run));
                    i = j;
                }
            }
            pointers.extend(p.pointers.iter().copied());
            if let Some(w) = &p.words {
                out.add_text(self.w[which], w);
            }
            if let Some(x) = &p.stitches {
                out.add_pre_tokenized_text(self.x[which], x.clone());
            }
        }
        // `r_piece` is one set of terms for the span: each pointer piece once.
        pointers.into_iter().for_each(|n| out.add_u64(self.r_piece, n));
        for (which, t) in texts.iter().enumerate() {
            if let Some((_, Some(Planned { preview: Some(pv), .. }))) = t {
                out.add_text(self.pv[which], pv);
            }
        }
        if out.held_bytes() != made_with {
            crate::store::testing::DOCUMENTS_GREW.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        out
    }

    /// The input (`which` 0) or the output (1) of a stored span.
    pub fn text<'a>(&self, d: &'a TantivyDocument, which: usize) -> std::borrow::Cow<'a, str> {
        stored_text(d, [self.input, self.output][which], self.r_end[which])
    }

    /// The first `n` characters of the input (`which` 0) or the output (1) of a stored span. Of a text with many
    /// values, only the values that hold these characters are copied.
    pub fn text_start(&self, d: &TantivyDocument, which: usize, n: usize) -> String {
        let (mut out, mut left) = (String::new(), n);
        for v in d.get_all([self.input, self.output][which]).chain(d.get_all(self.r_end[which])).filter_map(|v| v.as_str()) {
            let end = v.char_indices().nth(left).map_or(v.len(), |(i, _)| i);
            out.push_str(&v[..end]);
            if end < v.len() {
                break;
            }
            left -= v.chars().count();
        }
        out
    }

    /// The span of a stored document.
    ///
    /// An error: the stored text of `events` cannot be read as JSON. The store wrote that text itself (`to_doc`),
    /// so with a store of this build it does not happen: an accepted span has at most 64 levels, and a span that
    /// an older build took as JSON has at most 126, which the reader reads (test
    /// `the_events_of_an_older_build_read_back`). It can happen for a span that Rust code gave to an older build
    /// with 128 levels or more, and for a damaged file. Then the read fails and names the span. (Before, such a
    /// span came back with NO events, without a word: a wrong answer, and a wrong export.)
    pub fn from_doc(&self, d: &TantivyDocument) -> Result<Span> {
        let s = |f: Field| d.get_first(f).and_then(|v| v.as_str()).map(str::to_owned);
        let i = |f: Field| d.get_first(f).and_then(|v| v.as_i64());
        let u = |f: Field| d.get_first(f).and_then(|v| v.as_u64());
        let events = match d.get_first(self.events).and_then(|v| v.as_str()) {
            None => None,
            Some(text) => Some(crate::json::from_str(text).map_err(|e| {
                let what = format!("the stored events of span {:?} of trace {:?} cannot be read ({e})", s(self.span_id).unwrap_or_default(), s(self.trace_id).unwrap_or_default());
                Error::Io(std::io::Error::new(std::io::ErrorKind::InvalidData, what))
            })?),
        };
        Ok(Span {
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
            input: self.text(d, 0).into_owned(),
            output: self.text(d, 1).into_owned(),
            attributes: d.get_first(self.attributes).map(|v| serde_json::to_value(OwnedValue::from(v)).unwrap_or_default()),
            events,
            cache_read_tokens: u(self.cache_read_tokens).unwrap_or_default(),
            cache_write_tokens: u(self.cache_write_tokens).unwrap_or_default(),
            reasoning_tokens: u(self.reasoning_tokens).unwrap_or_default(),
            time_to_first_token_ms: u(self.first_token_ms),
            input_cost: u(self.input_cost_nanos).map(|n| n as f64 / 1e9),
            output_cost: u(self.output_cost_nanos).map(|n| n as f64 / 1e9),
            cost_computed: d.get_first(self.cost_computed).and_then(|v| v.as_bool()).unwrap_or(false),
        })
    }
}

/// The input or the output of a stored span: all values of `field` in the document, one after the other, and
/// then its end bytes (the value of `end`: `r_in_end`, `r_out_end`). No value: the text is empty. Every read of
/// these two texts from a document goes through here, or through `Fields::text_start`.
///
/// A text that is not cut has one value or none. A text that is cut (ANU-72, docs/DESIGN-PIECES.md 5.1) has one
/// value for each own piece, and its end bytes apart. Build step 3 adds here what a document alone does not
/// give: the pieces that another span holds.
fn stored_text(d: &TantivyDocument, field: Field, end: Field) -> std::borrow::Cow<'_, str> {
    let values = || d.get_all(field).chain(d.get_all(end)).filter_map(|v| v.as_str());
    let mut first = values();
    match (first.next(), first.next()) {
        (None, _) => "".into(),
        (Some(one), None) => one.into(),
        _ => {
            // Exactly its bytes: the string of a text goes into the answer, and one that grew keeps up to as much room
            // again (D611).
            let mut text = String::with_capacity(values().map(str::len).sum());
            text.extend(values());
            text.into()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a store holds of a span of an OLDER build, from before the depth rule: its document. Events and
    /// attributes of 126 levels (the deepest that came in as JSON) come back as they are, and so do 127, the
    /// deepest that the reader of the stored text reads. `to_doc` does not ask the depth rule: it is also the way
    /// of a record of the log that is applied again.
    ///
    /// A stored text of events that cannot be read is an ERROR that names the span: 128 levels and more (only a
    /// span that Rust code gave to an older build), or a text that is damaged. Before, such a span came back with
    /// no events and no word.
    #[test]
    fn the_events_of_an_older_build_read_back() {
        use serde_json::Value;
        let fields = Fields::new(&schema()).unwrap();
        let lists = |levels: usize| (1..levels).fold(serde_json::json!([1, "a"]), |v, _| Value::Array(vec![v]));
        let objects = |levels: usize| (1..levels).fold(serde_json::json!({"k": 1}), |v, _| Value::Object(serde_json::Map::from_iter([("k".to_string(), v)])));
        for (levels, read) in [(1, true), (64, true), (65, true), (126, true), (127, true), (128, false), (300, false)] {
            let mut span = Span::new("t", "s", "k", 1);
            (span.attributes, span.events) = (Some(objects(levels)), Some(lists(levels)));
            assert_eq!(span.check_depth().is_ok(), levels <= 64);
            let (d, _) = fields.to_doc(span.clone(), [None, None]).unwrap();
            match fields.from_doc(&d) {
                Ok(back) => assert!(read && back == span, "{levels} levels: the span is not the span that was stored"),
                Err(e) => assert!(!read && e.to_string().contains(r#"the stored events of span "s" of trace "t" cannot be read (recursion limit exceeded"#), "{levels} levels: {e}"),
            }
        }
        let mut d = TantivyDocument::default();
        d.add_text(fields.trace_id, "t");
        d.add_text(fields.span_id, "s");
        d.add_text(fields.events, r#"[{"name":"x"},"#);
        let e = fields.from_doc(&d).err().expect("a damaged text of events was read").to_string();
        assert!(e.contains(r#"the stored events of span "s" of trace "t" cannot be read"#), "{e}");
    }

    /// `Fields::text` gives all values of a text, in order, and then its end bytes; `from_doc` reads the two texts
    /// through it. A text that is empty has no value in the document of a span, and reads back empty.
    #[test]
    fn a_text_is_all_its_values() {
        let fields = Fields::new(&schema()).unwrap();
        let mut span = Span::new("t", "s", "tool_call", 1);
        span.output = "one value".into();
        let (d, cuts) = fields.to_doc(span.clone(), [None, None]).unwrap();
        assert_eq!((d.get_all(fields.input).count(), d.get_all(fields.output).count(), cuts.iter().all(Option::is_none)), (0, 1, true));
        let flag = |f: Field| d.get_first(f).and_then(|v| v.as_bool());
        assert_eq!((flag(fields.has_input), flag(fields.has_output)), (Some(false), Some(true)));
        assert_eq!((fields.text(&d, 0), fields.text(&d, 1)), ("".into(), "one value".into()));
        assert_eq!(serde_json::to_string(&fields.from_doc(&d).unwrap()).unwrap(), serde_json::to_string(&span).unwrap());
        // several values (a text that is cut): one after the other, nothing between them, then the end bytes
        let mut d = TantivyDocument::default();
        for v in ["first piece, ", "second\n", "", "thírd"] {
            d.add_text(fields.input, v);
        }
        d.add_text(fields.r_end[0], " ...\n");
        d.add_text(fields.output, "a");
        d.add_text(fields.output, "b");
        assert_eq!((fields.text(&d, 0), fields.text(&d, 1)), ("first piece, second\nthírd ...\n".into(), "ab".into()));
        let read = fields.from_doc(&d).unwrap();
        assert_eq!((read.input.as_str(), read.output.as_str()), ("first piece, second\nthírd ...\n", "ab"));
        // the first characters of a text: from as many values as they need, the end bytes too
        let whole = read.input.clone();
        for n in 0..whole.chars().count() + 3 {
            assert_eq!(fields.text_start(&d, 0, n), whole.chars().take(n).collect::<String>(), "{n} characters");
        }
        assert_eq!((fields.text_start(&d, 1, 1), fields.text_start(&d, 1, 2), fields.text_start(&d, 1, 9)), ("a".into(), "ab".into(), "ab".into()));
        // an end with no input value before it is still the text (a document that a later build step can make)
        let mut d = TantivyDocument::default();
        d.add_text(fields.r_end[1], "!!");
        assert_eq!((fields.text(&d, 0), fields.text(&d, 1), fields.text_start(&d, 1, 1)), ("".into(), "!!".into(), "!".into()));
    }

    /// `to_doc` with a cutter (a store with `Options::pieces`): a text of 256 bytes or more is cut here, with the
    /// identity of each piece in the hour of the span, and is left out of the document; a shorter text and an empty
    /// one are as before. `put_texts` puts a text that is written whole in the place where `to_doc` puts it: the
    /// document is then the document of `to_doc` with no cutter, value for value, in the same order.
    #[test]
    fn a_long_text_is_cut_and_put_back_in_its_place() {
        let fields = Fields::new(&schema()).unwrap();
        crate::store::testing::CUT_ALL.set(true);
        let seen = crate::seen::Seen::default();
        crate::store::testing::CUT_ALL.set(false);
        let long: String = (0..2000).map(|i| format!("word{} ", i * 7 % 311)).collect();
        let mut span = Span::new("t", "s", "tool_call", 3 * 3_600_000 + 5);
        (span.input, span.output, span.attributes, span.events) = (format!("{long} ...\n\n"), "short".into(), Some(serde_json::json!({"a": 1})), Some(serde_json::json!([{"name": "e"}])));
        let (d, cuts) = fields.to_doc(span.clone(), seen.cut(std::slice::from_ref(&span)).remove(0)).unwrap();
        let c = cuts[0].as_ref().expect("the long input is cut");
        assert!(cuts[1].is_none() && c.text == span.input && c.pieces.len() > 5 && c.end == long.len() - 1, "{} pieces", c.pieces.len());
        let mut from = 0;
        for (i, (end, _)) in c.pieces.iter().enumerate() {
            assert_eq!(c.ids[i], seen.hasher.piece(3, &span.input.as_bytes()[from..*end]), "the identity of piece {i}, in the hour of the span");
            from = *end;
        }
        assert_eq!((d.get_all(fields.input).count(), d.get_all(fields.output).count()), (0, 1));
        let texts = [Some((c.text.as_str(), None)), None];
        let room = fields.texts_room(&d, &texts);
        let whole = fields.put_texts(d, texts, room);
        let (plain, _) = fields.to_doc(span.clone(), [None, None]).unwrap();
        let values = |d: &TantivyDocument| d.field_values().map(|(f, v)| (f, format!("{:?}", OwnedValue::from(v)))).collect::<Vec<_>>();
        assert_eq!(values(&whole), values(&plain));
        assert_eq!(fields.from_doc(&whole).unwrap(), span);
    }

    /// The room that the writer thread asks for BEFORE it makes the document of a planned text is never too small: the
    /// document is made with it and does not grow, not even for the number of the trace. And it is not far too large:
    /// a load holds that much (`Bulk::room`). Plans of every shape: many pointers in runs of every length, gaps, words,
    /// stitches with every kind of text, stored previews, end bytes, one text or two.
    #[test]
    fn the_room_of_a_planned_document_is_enough() {
        let fields = Fields::new(&schema()).unwrap();
        let mut x = 0x9e37_79b9_7f4a_7c15u64;
        let mut r = move |n: u64| {
            x = x.wrapping_mul(0x5851_f42d_4c95_7f2d).wrapping_add(0x1405_7b7e_f767_814f);
            (x >> 33) % n
        };
        let grew = || crate::store::testing::DOCUMENTS_GREW.load(std::sync::atomic::Ordering::Relaxed);
        let before = grew();
        let (mut most, mut stitched) = (0f64, 0);
        for case in 0..2000 {
            let mut span = Span::new("trace", "span", "tool_call", 5);
            span.attributes = (r(2) == 0).then(|| serde_json::json!({"a": [1, {"b": "c"}], "n": 1.5}));
            let many = r(4) == 0;
            if many {
                // Many values inside the attributes: the address of each is longer with a long text before them.
                span.attributes = Some((0..r(300)).map(|i| (i.to_string(), serde_json::json!([[], true, {"": null}, i, ""]))).collect());
            }
            if r(4) == 0 {
                // Every field that a span can have.
                let some = || Some("x".repeat(3));
                (span.parent_span_id, span.model, span.user_id, span.session_id, span.service, span.environment, span.error) = (some(), some(), some(), some(), some(), some(), some());
                (span.name, span.tags, span.ended_at, span.status) = ("n".into(), vec!["t".into(); r(5) as usize], Some(9), Status::Error);
                (span.cost, span.input_cost, span.output_cost, span.time_to_first_token_ms) = (Some(1.0), Some(0.5), Some(0.5), Some(1));
                (span.input_tokens, span.output_tokens, span.cache_read_tokens, span.cache_write_tokens, span.reasoning_tokens) = (9, 9, 1, 1, 1);
                (span.input, span.output, span.cost_computed) = ("i".repeat(r(300) as usize), "o".into(), true);
            }
            let room = doc_bytes(&span, span.input.len() + span.output.len(), None);
            let (d, _) = fields.to_doc(span, [None, None]).unwrap();
            assert_eq!(d.data_room(), room, "case {case}: the document of the span grew");
            let text: String = (0..1 + r(3000)).map(|i| ["wörd ", "a", " ", "\n"][(i * 7 % 4) as usize]).collect();
            let plan = |r: &mut dyn FnMut(u64) -> u64| {
                let ends: Vec<usize> = text.char_indices().map(|(i, _)| i).filter(|_| r(40) == 0).chain([text.len()]).collect();
                let mut p = Planned { end: *ends.last().unwrap() - r(2) as usize * (text.len() > 2 && text.is_char_boundary(text.len() - 1)) as usize, ..Default::default() };
                let mut from = 0;
                for to in ends.iter().map(|e| *e.min(&p.end)) {
                    p.values.push((r(4) != 0).then_some((from, to)));
                    from = to;
                }
                p.own = (r(1 << 40), p.values.iter().flatten().count() as u32 + r(2) as u32 * r(2000) as u32);
                p.o = (0..p.own.1 as u64).collect();
                if r(3) != 0 {
                    let (mut recipe, mut n) = (Vec::new(), r(1 << 40));
                    for _ in 0..1 + r(50) {
                        let run = 1 + r(700) * r(2);
                        recipe.extend(n..n + run);
                        n = if r(2) == 0 { n + run + 1 + r(9) } else { r(1 << 40) };
                    }
                    p.pointers = recipe.iter().copied().filter(|_| r(3) != 0).collect();
                    p.recipe = Some(recipe);
                }
                p.words = (r(2) == 0).then(|| text.repeat(1 + r(3) as usize));
                p.preview = (r(3) == 0).then(|| text.chars().take(200).collect());
                p.stitches = (r(2) == 0).then(|| {
                    let word = ["w", "wörd", "日本", "\"\\\"", "\u{2}\u{1f}", "0123456789"];
                    let tokens = (0..r(60)).map(|_| tantivy::tokenizer::Token { offset_from: 0, offset_to: 0, position: r(u32::MAX as u64) as usize, text: word[r(6) as usize].repeat(1 + r(5) as usize), position_length: 1 }).collect();
                    tantivy::tokenizer::PreTokenizedString { text: String::new(), tokens }
                });
                p
            };
            let (a, b) = (plan(&mut r), plan(&mut r));
            stitched += usize::from(a.stitches.is_some());
            let texts = [(r(5) != 0).then_some((text.as_str(), (r(6) != 0).then_some(&a))), (r(2) == 0).then_some((text.as_str(), (r(6) != 0).then_some(&b)))];
            let room = fields.texts_room(&d, &texts);
            let mut doc = fields.put_texts(d, texts, room);
            assert_eq!(grew(), before, "case {case}: the document grew over its room {room:?}");
            let held = doc.held_bytes();
            doc.add_u64(fields.trace_num, u64::MAX);
            assert_eq!(doc.held_bytes(), held, "case {case}: the number of the trace did not fit");
            // What the document needs, with no room left over.
            doc.shrink_to_fit();
            if doc.held_bytes() > 20_000 && !many {
                most = most.max(held as f64 / doc.held_bytes() as f64);
            }
        }
        assert!(stitched > 500 && most < 1.5, "{stitched} {most}");
    }

    /// The fields of pieces are the last 15 of the schema, with the options of the design (2.1): no fieldnorms,
    /// `r_piece` as terms only, the words fields with no positions, the stitches with positions and not stored,
    /// the previews stored only.
    #[test]
    fn the_fields_of_pieces() {
        let (all, before) = (schema(), before_pieces().build());
        let names = |s: &Schema| s.fields().map(|(_, e)| e.name().to_string()).collect::<Vec<_>>();
        let new = vec!["p_in", "p_out", "o_in", "o_out", "r_in", "r_out", "r_in_end", "r_out_end", "r_piece", "w_in", "w_out", "x_in", "x_out", "pv_in", "pv_out"];
        // The test format 15 (the test feature `test-next-format`): one more column, the FIRST field, so every field
        // has another number than in format 14.
        assert_eq!(names(&before)[0], if cfg!(feature = "test-next-format") { f::X_NEXT } else { f::DOC_TYPE });
        assert_eq!(names(&all), names(&before).into_iter().chain(new.into_iter().map(str::to_string)).collect::<Vec<_>>());
        let options: Vec<serde_json::Value> = all.fields().skip(before.fields().count()).map(|(_, e)| serde_json::to_value(e).unwrap()["options"].clone()).collect();
        let column = serde_json::json!({"indexed": false, "fieldnorms": false, "fast": true, "stored": false});
        let end = serde_json::json!({"stored": true, "fast": false});
        let words = serde_json::json!({"indexing": {"record": "basic", "fieldnorms": false, "tokenizer": "whitespace"}, "stored": false, "fast": false});
        let terms = serde_json::json!({"indexed": true, "fieldnorms": false, "fast": false, "stored": false});
        let stitches = serde_json::json!({"indexing": {"record": "position", "fieldnorms": false, "tokenizer": "raw"}, "stored": false, "fast": false});
        let want: Vec<serde_json::Value> = [vec![column; 6], vec![end.clone(); 2], vec![terms], vec![words; 2], vec![stitches; 2], vec![end; 2]].concat();
        assert_eq!(options, want);
    }
}
