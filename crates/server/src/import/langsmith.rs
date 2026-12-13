//! A LangSmith run as a Magpie span (`--format langsmith`).
//!
//! The input is one run per line, as JSON, with the field names of LangSmith's "Run (span) data format"
//! (https://docs.langchain.com/langsmith/run-data-format, read 2026-11-30). That is what the runs API returns
//! and what the bulk export writes as Parquet columns. The test file `tests/samples/langsmith-run.json` is the
//! example of that page.
//!
//! | Magpie field | taken from |
//! |---|---|
//! | `traceId`, `spanId`, `parentSpanId` | `trace_id` (a root run with none: its `id`), `id`, `parent_run_id` |
//! | `startedAt`, `endedAt` | `start_time`, `end_time` (text without a zone is UTC) |
//! | `name` | `name` |
//! | `kind` | `run_type`: `llm` -> `model_generation`, `tool` -> `tool_call`, `embedding` -> `embeddings`, `retriever` -> `retrieval`, others as they are (`chain`, `prompt`, `parser`) |
//! | `inputTokens`, `outputTokens`, `cost`, `inputCost`, `outputCost` | `prompt_tokens`, `completion_tokens`, `total_cost`, `prompt_cost`, `completion_cost`, of `llm` and `embedding` runs only: LangSmith puts the totals of a trace on its parent runs, and counting both counts twice |
//! | `timeToFirstTokenMs` | `first_token_time` minus `start_time`, of `llm` runs |
//! | `model` | `extra.metadata.ls_model_name` (docs.langchain.com/langsmith/log-llm-trace), else `extra.invocation_params.model` or `.model_name` (what LangChain's model classes send; not in the docs read) |
//! | `sessionId` | `extra.metadata.session_id` or `.thread_id` (LangSmith's two thread keys, docs.langchain.com/langsmith/threads). NOT the run's `session_id`: that is the id of the project |
//! | `userId` | `extra.metadata.user_id` |
//! | `tags` | `tags` |
//! | `status`, `error` | `error` (then the status is `error`); else `status` `success` -> `ok`, `error` -> `error` |
//! | `input`, `output` | `inputs`, `outputs` as readable text (the rule of the OpenTelemetry mapping, `genai/text.rs`; of a `tool` run: data) |
//! | `attributes` | `metadata`: `extra.metadata`; `langsmith`: the project id, the rest of `extra`, and the token and cost numbers that were not used; `magpie.mapping` |
//! | not set | `cacheReadTokens`, `cacheWriteTokens`, `reasoningTokens`: the run format has no field for them |
//! | `events` | `events` |
//! | scores | `feedback_stats`: one score per key with the average as its value, on the span (a root run: on the trace), source `langsmith` |
//!
//! `inputs`, `outputs`, `extra`, `events` and `feedback_stats` may be JSON text in place of a JSON value: a
//! Parquet export keeps them as text columns.
// ponytail: a score is the average of a run's feedback, because that is what a run row holds. The single
// feedback rows (with comments) are a second export of LangSmith; map them when a user brings such a file.

use magpiedb::{Score, Span, Status};
use serde_json::{json, Map, Value};

use crate::genai::run_texts;

/// Goes into every span's attributes as `magpie.mapping`. Change it when the same run would give another span.
/// 2: the inputs and outputs keep every key (the rule of mapping 4 of `genai.rs`, F-RC-1).
const MAPPING: &str = "langsmith-2";

/// A field that holds a JSON value, or the same as JSON text. The text is read with the plain reader, as the run
/// itself is (`import.rs`): the reader of `Value` takes a reserved key in its own way in this build.
fn value(v: &Value, key: &str) -> Value {
    match v.get(key) {
        Some(Value::String(s)) => magpiedb::internals::plain_json(s).unwrap_or_else(|_| Value::String(s.clone())),
        Some(x) => x.clone(),
        None => Value::Null,
    }
}

/// A text or a number as text; nothing for null, "" and other kinds.
fn text(v: Option<&Value>) -> Option<String> {
    match v {
        Some(Value::String(s)) if !s.is_empty() => Some(s.clone()),
        Some(Value::Number(n)) => Some(n.to_string()),
        _ => None,
    }
}

/// A number, also when it is written as text (a decimal column).
fn number(v: Option<&Value>) -> Option<f64> {
    match v {
        Some(Value::Number(n)) => n.as_f64(),
        Some(Value::String(s)) => s.trim().parse().ok(),
        _ => None,
    }
}

pub(super) fn map(run: &Value) -> Result<(Span, Vec<Score>), String> {
    if !run.is_object() {
        return Err("not a JSON object".into());
    }
    let id = text(run.get("id")).ok_or("no id: not a LangSmith run")?;
    let parent = text(run.get("parent_run_id"));
    let trace_id = text(run.get("trace_id")).or_else(|| parent.is_none().then(|| id.clone())).ok_or("no trace_id")?;
    let time = |key: &str| match run.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => super::parse_time(s).map(Some).ok_or_else(|| format!("{key} is not a time")),
        Some(_) => Err(format!("{key} is not a time")), // never the value (D267)
    };
    let started_at = time("start_time")?.ok_or("no start_time")?;
    let ended_at = time("end_time")?;
    let run_type = text(run.get("run_type")).unwrap_or_else(|| "chain".into());
    let kind = match run_type.as_str() {
        "llm" => "model_generation",
        "tool" => "tool_call",
        "embedding" => "embeddings",
        "retriever" => "retrieval",
        other => other,
    };

    let mut extra = match value(run, "extra") {
        Value::Object(m) => m,
        _ => Map::new(),
    };
    let metadata = match extra.remove("metadata") {
        Some(Value::Object(m)) => m,
        _ => Map::new(),
    };
    let params = extra.get("invocation_params");
    let model = text(metadata.get("ls_model_name")).or_else(|| ["model", "model_name"].iter().find_map(|k| text(params.and_then(|p| p.get(*k)))));
    let session_id = ["session_id", "thread_id"].iter().find_map(|k| text(metadata.get(*k)));
    let user_id = text(metadata.get("user_id"));

    let mut ls = Map::new();
    for key in ["session_id", "reference_example_id"] {
        if let Some(v) = run.get(key).filter(|v| !v.is_null()) {
            ls.insert(key.into(), v.clone());
        }
    }
    let count = |key: &str| run.get(key).and_then(Value::as_u64).unwrap_or(0);
    let model_call = matches!(kind, "model_generation" | "embeddings");
    let cost = |key: &str| number(run.get(key));
    let (input_tokens, output_tokens, costs) = if model_call {
        (count("prompt_tokens"), count("completion_tokens"), (cost("total_cost"), cost("prompt_cost"), cost("completion_cost")))
    } else {
        // The totals of the runs below: kept, not counted.
        for key in ["prompt_tokens", "completion_tokens", "total_tokens", "total_cost", "prompt_cost", "completion_cost"] {
            if let Some(v) = run.get(key).filter(|v| number(Some(v)).is_some_and(|n| n != 0.0)) {
                ls.insert(key.into(), v.clone());
            }
        }
        (0, 0, (None, None, None))
    };
    // A first token before the start is a wrong clock: no value.
    let time_to_first_token_ms = time("first_token_time")?.filter(|_| model_call).and_then(|t| u64::try_from(t - started_at).ok());
    if !extra.is_empty() {
        ls.insert("extra".into(), Value::Object(extra));
    }

    let error = text(run.get("error"));
    let status = match (error.is_some(), run.get("status").and_then(Value::as_str)) {
        (true, _) | (_, Some("error")) => Status::Error,
        (_, Some("success")) => Status::Ok,
        _ => Status::Unset,
    };
    let mut attributes = Map::new();
    if !metadata.is_empty() {
        attributes.insert("metadata".into(), Value::Object(metadata));
    }
    if !ls.is_empty() {
        attributes.insert("langsmith".into(), Value::Object(ls));
    }
    attributes.insert("magpie.mapping".into(), MAPPING.into());
    let events = match value(run, "events") {
        Value::Array(a) if !a.is_empty() => Some(Value::Array(a)),
        _ => None,
    };
    let tags = match run.get("tags") {
        Some(Value::Array(a)) => a.iter().filter_map(|t| text(Some(t))).collect(),
        _ => Vec::new(),
    };

    let mut scores = Vec::new();
    if let Value::Object(stats) = value(run, "feedback_stats") {
        for (name, stat) in stats {
            let Some(avg) = number(stat.get("avg")).filter(|a| a.is_finite()) else { continue };
            let n = stat.get("n").and_then(Value::as_u64).unwrap_or(1);
            scores.push(Score {
                span_id: parent.is_some().then(|| id.clone()),
                source: Some("langsmith".into()),
                comment: (n > 1).then(|| format!("the average of {n} feedback values")),
                ..Score::new(trace_id.clone(), name, avg, ended_at.unwrap_or(started_at))
            });
        }
    }

    let mut span = Span::new(trace_id, id, kind, started_at);
    span.parent_span_id = parent;
    span.name = text(run.get("name")).unwrap_or_default();
    (span.model, span.user_id, span.session_id, span.tags) = (model, user_id, session_id, tags);
    span.ended_at = ended_at;
    (span.input_tokens, span.output_tokens, span.time_to_first_token_ms) = (input_tokens, output_tokens, time_to_first_token_ms);
    (span.cost, span.input_cost, span.output_cost) = costs;
    (span.status, span.error) = (status, error);
    (span.input, span.output) = run_texts(&value(run, "inputs"), &value(run, "outputs"), kind == "tool_call", &mut attributes);
    (span.attributes, span.events) = (Some(json!(attributes)), events);
    Ok((span, scores))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The columns of a run that can be JSON TEXT (a Parquet export): the value of the text is the value that is
    /// stored. This build reads a reserved key of `serde_json` in its own way with the reader of `Value` (axum
    /// turns `raw_value` on; the tests ask for it too): an event `{"$serde_json::private::RawValue":"1"}` was
    /// stored as `1`.
    #[test]
    fn the_json_text_of_a_run_is_read_as_it_is() {
        let events = r#"[{"$serde_json::private::RawValue":"1"},{"kwargs":{"$serde_json::private::RawValue":"{","z":2},"name":"x"}]"#; // the keys in order
        let object = r#"{"$serde_json::private::RawValue":"[1,2]","k":{"$serde_json::private::RawValue":"1"}}"#;
        let stats = r#"{"quality":{"avg":0.5,"n":2,"$serde_json::private::RawValue":"1"}}"#;
        let run = json!({"id": "r", "start_time": "2026-01-01T00:00:00Z", "events": events, "inputs": object, "outputs": object, "extra": object, "feedback_stats": stats});
        let (span, scores) = map(&run).unwrap();
        assert_eq!(serde_json::to_string(&span.events.unwrap()).unwrap(), events, "the events of the run changed before they were stored");
        // The texts are made from the values: a value that was read as another value gives another text.
        assert!(span.input.contains("RawValue") && span.output.contains("RawValue"), "input {:?}, output {:?}", span.input, span.output);
        let attributes = serde_json::to_string(&span.attributes.unwrap()).unwrap();
        assert!(attributes.contains(r#""$serde_json::private::RawValue":"[1,2]""#), "extra: {attributes}");
        assert_eq!(scores.len(), 1);
    }
}
