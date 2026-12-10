//! The price table of the server (ANU-101, D-anu101-1 to D-anu101-5).
//!
//! - In the box: `prices/default.json` (built in; its README says how it is kept current). `--prices <file>` adds
//!   models or changes prices on top of it; `--no-builtin-prices` leaves only the file.
//! - The server prices a span BEFORE the store gets it (`settle`, from `ingest` and `import`), with
//!   `magpiedb::Prices::find`: a model name with a date, a cloud prefix or a path finds its family's price. The store
//!   itself gets no table: the server's table can change while a store is open (`Book::reload`), and a span that
//!   reaches the store with its cost keeps it.
//! - The file of `--prices` is read again when it changes (`Book::reload`, every 2 s from `main.rs`, as the key
//!   file). A file that cannot be read or is wrong is logged once, and the table before stays in use: a half-written
//!   file is not JSON and never replaces a good table.
//! - Spans with a model and tokens and no price are counted by model name (`Book::report`): one log line a minute,
//!   never a line per span.
//! - A span that is not a model call can carry its own cost (`own_cost`): a tool or another paid service.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, LazyLock, Mutex, RwLock};

use magpiedb::{Priced, Prices, Span};
use serde_json::Value;

/// The table in the box (`prices/default.json`).
pub const BUILTIN: &str = include_str!("../prices/default.json");

/// The most model names counted between two reports; more are counted together.
const MAX_NAMES: usize = 1000;
/// The longest model name kept for a report (in bytes, cut at a character).
const MAX_NAME: usize = 100;
/// Names in one report line.
const REPORT_NAMES: usize = 10;

/// The attribute of Magpie for a span's own cost in US dollars, on any kind of span (D-anu101-4). The sender says:
/// this is what THIS span cost, not the sum of the spans under it.
pub const OWN_COST: &str = "magpie.cost";
/// The cost attributes of other conventions (the ones `genai.rs` takes on a model call), taken on a span of these
/// kinds too. Not on an agent, workflow or other span around model calls: those report the sum of the calls under
/// them, and a sum per trace would count it twice.
const COST_KEYS: &[&str] = &["gen_ai.usage.cost", "llm.cost.total"];
const LEAF_KINDS: &[&str] = &["tool_call", "retrieval", "retriever", "reranker"];
/// The largest cost of a span (as `genai.rs` and the store).
const MAX_COST: f64 = 1.8e10;

/// The built-in table, read once.
pub fn builtin() -> Prices {
    static T: LazyLock<Prices> = LazyLock::new(|| serde_json::from_str(BUILTIN).expect("prices/default.json is a valid price table (test prices.rs)"));
    T.clone()
}

/// The table of the server and what it could not price.
pub struct Book {
    file: Option<PathBuf>,
    builtin: bool,
    table: RwLock<Prices>,
    /// The file as last read (or the read error): an unchanged file is not parsed again, a bad one is told once.
    seen: Mutex<Option<Result<Vec<u8>, String>>>,
    /// Model name -> spans with no price, since the last report. `None` key: the names over `MAX_NAMES`.
    unpriced: Mutex<HashMap<Option<String>, u64>>,
}

impl Book {
    /// The table in the box (unless `builtin` is false) and the file over it. A file that cannot be read or is
    /// wrong is an error here: the server does not start with it.
    pub fn open(file: Option<PathBuf>, builtin: bool) -> Result<Book, String> {
        let b = Book { file, builtin, table: RwLock::new(Prices::default()), seen: Mutex::new(None), unpriced: Mutex::new(HashMap::new()) };
        if b.file.is_some() {
            b.reload()?;
        } else {
            *b.table.write().unwrap() = b.base();
        }
        Ok(b)
    }

    fn base(&self) -> Prices {
        if self.builtin {
            builtin()
        } else {
            Prices::default()
        }
    }

    /// Reads the file again. `Ok(Some(n))`: it changed and the table has `n` models now. `Ok(None)`: no file, or no
    /// change since the last call. `Err`: the file cannot be read or is not a price table; the table from before
    /// stays in use, and the same bad file gives `Ok(None)` next time.
    pub fn reload(&self) -> Result<Option<usize>, String> {
        let Some(path) = &self.file else { return Ok(None) };
        let raw = std::fs::read(path).map_err(|e| e.to_string());
        {
            let mut seen = self.seen.lock().unwrap();
            if seen.as_ref() == Some(&raw) {
                return Ok(None);
            }
            *seen = Some(raw.clone());
        }
        let over: Prices = raw
            .and_then(|raw| serde_json::from_slice(&raw).map_err(|e| e.to_string()))
            .map_err(|e| format!("price table {}: {e}", path.display()))?;
        let table = self.base().with(&over);
        let n = table.len();
        *self.table.write().unwrap() = table;
        Ok(Some(n))
    }

    /// The table now.
    pub fn table(&self) -> Prices {
        self.table.read().unwrap().clone()
    }

    /// What the start line says.
    pub fn describe(&self) -> String {
        let n = self.table().len();
        match (&self.file, self.builtin) {
            (None, true) => format!("price table: {n} models (the table in the box)"),
            (Some(f), true) => format!("price table: {n} models (the table in the box and {}, read again when it changes)", f.display()),
            (Some(f), false) => format!("price table: {n} models ({}, read again when it changes)", f.display()),
            (None, false) => "no price table".into(),
        }
    }

    /// Prices the spans of one write, before the store gets them: a span's own cost first (`own_cost`), then the
    /// table. A model with tokens and no price is counted for `report`.
    pub fn settle(&self, spans: &mut [Span]) {
        let table = self.table();
        let mut missing: Vec<&str> = Vec::new();
        for s in spans.iter_mut() {
            own_cost(s);
            if table.is_empty() {
                continue;
            }
            if table.settle(s) == Priced::NoPrice {
                // `settle` gives NoPrice only to a span with a model.
                missing.push(s.model.as_deref().unwrap_or(""));
            }
        }
        if missing.is_empty() {
            return;
        }
        let mut u = self.unpriced.lock().unwrap();
        for m in missing {
            let name = Some(cut(m).to_string());
            let key = if u.len() < MAX_NAMES || u.contains_key(&name) { name } else { None };
            *u.entry(key).or_insert(0) += 1;
        }
    }

    /// One log line on the spans that got no price since the last call (and the counts start again), or None.
    pub fn report(&self) -> Option<String> {
        let counts = std::mem::take(&mut *self.unpriced.lock().unwrap());
        if counts.is_empty() {
            return None;
        }
        let total: u64 = counts.values().sum();
        let mut named: Vec<(String, u64)> = counts.iter().filter_map(|(k, n)| k.clone().map(|k| (k, *n))).collect();
        named.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        let more = named.len().saturating_sub(REPORT_NAMES) + usize::from(counts.contains_key(&None));
        let list: Vec<String> = named.iter().take(REPORT_NAMES).map(|(m, n)| format!("{m:?} ({n})")).collect();
        let tail = if more > 0 { format!(" and more names ({more})") } else { String::new() };
        Some(format!(
            "no price for {total} span(s) with tokens, by model: {}{tail}. They are stored with no cost. Add the models to the --prices file (it is read again when it changes; README: Cost)",
            list.join(", ")
        ))
    }
}

fn cut(m: &str) -> &str {
    if m.len() <= MAX_NAME {
        return m;
    }
    let mut end = MAX_NAME;
    while !m.is_char_boundary(end) {
        end -= 1;
    }
    &m[..end]
}

/// A span's own cost from its attributes, when it has no cost: `magpie.cost` on any span, or the cost attributes
/// of other conventions on a tool call or a retrieval. US dollars, a number (or a text of a number) from 0 to
/// 1.8e10; the attribute is taken out of the attributes (as `genai.rs` does). Any other value stays where it is.
pub fn own_cost(s: &mut Span) {
    if s.cost.is_some() || s.input_cost.is_some() || s.output_cost.is_some() {
        return;
    }
    let Some(Value::Object(a)) = s.attributes.as_mut() else { return };
    let dollars = |v: &Value| {
        let x = match v {
            Value::Number(n) => n.as_f64(),
            Value::String(t) => t.trim().parse::<f64>().ok(),
            _ => None,
        }?;
        (x.is_finite() && (0.0..=MAX_COST).contains(&x)).then_some(x)
    };
    let leaf = LEAF_KINDS.contains(&s.kind.as_str());
    let keys = std::iter::once(OWN_COST).chain(COST_KEYS.iter().copied().filter(|_| leaf));
    for k in keys {
        if let Some(c) = a.get(k).and_then(dollars) {
            a.remove(k);
            s.cost = Some(c);
            return;
        }
    }
}

static BOOK: LazyLock<RwLock<Arc<Book>>> = LazyLock::new(|| RwLock::new(Arc::new(Book::open(None, true).expect("the table in the box"))));

/// The book of this process: `magpie-server` installs its own at start (`main.rs`). Until then: the table in the
/// box (a `Server` made in a test prices as the binary does with no flag).
pub fn install(b: Arc<Book>) {
    *BOOK.write().unwrap() = b;
}

pub fn current() -> Arc<Book> {
    BOOK.read().unwrap().clone()
}

/// `current().settle(spans)`.
pub fn settle(spans: &mut [Span]) {
    current().settle(spans);
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn call(model: &str, input: u64, output: u64) -> Span {
        let mut s = Span::new("t", "s", "model_generation", 1_796_860_800_000);
        s.model = Some(model.into());
        (s.input_tokens, s.output_tokens) = (input, output);
        s
    }

    #[test]
    fn the_table_in_the_box_reads_and_each_price_has_a_source_and_a_day() {
        let t = builtin();
        assert!(t.len() >= 30, "{}", t.len());
        let raw: Value = serde_json::from_str(BUILTIN).unwrap();
        for (model, v) in raw["perMillionTokens"].as_object().unwrap() {
            let list = v.as_array().cloned().unwrap_or_else(|| vec![v.clone()]);
            for e in list {
                assert!(e["source"].as_str().is_some_and(|s| s.starts_with("https://")), "{model}: no source");
                assert!(e["checked"].as_str().is_some_and(|d| d.len() == 10), "{model}: no checked day");
            }
            assert_eq!(t.find(model), Some(model.as_str()), "{model}");
        }
    }

    /// Every text model of the three source pages (read 2026-12-10) has a price, with the names that apps and
    /// gateways send; a name that is another model never gets its neighbour's price.
    #[test]
    fn the_models_of_the_source_pages_and_their_neighbours() {
        let t = builtin();
        for (name, want) in [
            ("gpt-6-sol", Some("gpt-6-sol")),
            ("gpt-5.6-sol", Some("gpt-5.6-sol")),
            ("gpt-5.6-terra", Some("gpt-5.6-terra")),
            ("gpt-5.6-luna", Some("gpt-5.6-luna")),
            ("gpt-5.5", Some("gpt-5.5")),
            ("gpt-5.5-pro", Some("gpt-5.5-pro")),
            ("gpt-5.4", Some("gpt-5.4")),
            ("gpt-5.4-2026-03-05", Some("gpt-5.4")),
            ("gpt-5.4-pro", Some("gpt-5.4-pro")),
            ("gpt-5.4-mini", Some("gpt-5.4-mini")),
            ("gpt-5.4-mini-2026-03-17", Some("gpt-5.4-mini")),
            ("gpt-5.4-nano", Some("gpt-5.4-nano")),
            ("gpt-5.2", Some("gpt-5.2")),
            ("gpt-5.2-pro", Some("gpt-5.2-pro")),
            ("gpt-5.1", Some("gpt-5.1")),
            ("gpt-5", Some("gpt-5")),
            ("gpt-5-2025-08-07", Some("gpt-5")),
            ("gpt-5-mini", Some("gpt-5-mini")),
            ("gpt-5-mini-2025-08-07", Some("gpt-5-mini")),
            ("gpt-5-nano", Some("gpt-5-nano")),
            ("gpt-5-pro", Some("gpt-5-pro")),
            ("gpt-4.1", Some("gpt-4.1")),
            ("gpt-4.1-2025-04-14", Some("gpt-4.1")),
            ("gpt-4.1-mini", Some("gpt-4.1-mini")),
            ("gpt-4o", Some("gpt-4o")),
            ("gpt-4o-2024-08-06", Some("gpt-4o")),
            ("gpt-4o-mini", Some("gpt-4o-mini")),
            ("o3", Some("o3")),
            ("o3-2025-04-16", Some("o3")),
            ("o3-pro", Some("o3-pro")),
            ("chat-latest", Some("chat-latest")),
            ("gpt-5.3-codex", Some("gpt-5.3-codex")),
            ("gpt-5-search-api", Some("gpt-5-search-api")),
            ("openai/gpt-5.4:exacto", Some("gpt-5.4")),
            ("gemini-3-flash-preview", Some("gemini-3-flash-preview")),
            ("google/gemini-3-flash-preview", Some("gemini-3-flash-preview")),
            ("gemini-3.6-flash-001", Some("gemini-3.6-flash")),
            ("gemini-3.1-pro-preview-customtools", Some("gemini-3.1-pro-preview-customtools")),
            ("anthropic/claude-sonnet-4.5", Some("claude-sonnet-4-5")),
            ("anthropic/claude-opus-4.1", Some("claude-opus-4-1")),
            ("anthropic/claude-haiku-5.5", Some("claude-haiku-5-5")),
            // Neighbours that are other models (or not on the pages): no price, never the price of a name above.
            ("gpt-6.2-sol-mini", None),
            ("gpt-6-sol-mini", None),
            ("gpt-5.4-micro", None),
            ("gpt-4.1-nano", None),
            // A snapshot with its own price that the provider shut down (2026-10-23) and that no source page
            // prices any more: $5 / $15 on gateways, not `gpt-4o`'s $2.50 / $10.
            ("gpt-4o-2024-05-13", None),
            ("openai/gpt-4o-2024-05-13", None),
            ("azure/gpt-4o-2024-05-13", None),
            ("gpt-4o-mini-tts", None),
            ("gpt-4o-transcribe", None),
            ("gpt-4o-mini-transcribe", None),
            ("gpt-realtime", None),
            ("o3-mini", None),
            ("o4-mini", None),
            ("gpt-5-codex", None),
            ("gpt-5-chat-latest", None),
            ("gpt-6-cyber", None),
            ("gpt-6.2-astra-healthcare", None),
            ("ft:gpt-4.1-2025-04-14:my-org::abc123", None),
            ("gemini-3-flash", None),
            ("gemini-3.1-flash-lite-preview", None),
            ("gemini-3.8-flash-tts", None),
            ("gemini-3.8-flash-lite", None),
            ("gemini-4-argon-cyber-permissive", None),
            ("gemini-flash-latest", None),
            ("claude-sonnet-latest", None),
            ("anthropic/claude-3.5-sonnet", None),
        ] {
            assert_eq!(t.find(name), want, "{name}");
        }
        // Prices of the page (per million: input, output, cached input; long context above 272K input tokens).
        let cost = |model: &str, input: u64, output: u64| {
            let mut s = [call(model, input, output)];
            Book::open(None, true).unwrap().settle(&mut s);
            (s[0].input_cost, s[0].output_cost)
        };
        assert_eq!(cost("gpt-6-sol", 100_000, 100_000), (Some(0.2), Some(1.0)));
        assert_eq!(cost("gpt-6-sol", 1_000_000, 100_000), (Some(4.0), Some(1.5)), "above 272K input tokens: the long-context price");
        assert_eq!(cost("gpt-5.4-mini", 1_000_000, 1_000_000), (Some(0.75), Some(4.5)));
        assert_eq!(cost("gpt-5.5", 300_000, 1_000_000), (Some(3.0), Some(45.0)));
        assert_eq!(cost("gemini-3-flash-preview", 1_000_000, 1_000_000), (Some(0.5), Some(3.0)));
    }

    #[test]
    fn a_dated_or_cloud_name_gets_its_family_price() {
        let b = Book::open(None, true).unwrap();
        // claude-sonnet-4-5: $3 in, $15 out per million (the source page of the table, 2026-12-10).
        let mut spans = vec![
            call("claude-sonnet-4-5-20250929", 1_000_000, 1_000_000),
            call("us.anthropic.claude-sonnet-4-5-20250929-v1:0", 1_000_000, 1_000_000),
            call("claude-sonnet-4-5@20250929", 1_000_000, 1_000_000),
            call("made-up-model-x", 10, 10),
            call("made-up-model-x", 10, 10),
            call("made-up-model-y", 10, 10),
        ];
        b.settle(&mut spans);
        for s in &spans[..3] {
            assert_eq!((s.input_cost, s.output_cost, s.cost_computed), (Some(3.0), Some(15.0), true), "{:?}", s.model);
        }
        assert_eq!(spans[3].cost, None);
        let line = b.report().unwrap();
        assert!(line.contains("no price for 3 span(s)") && line.contains("\"made-up-model-x\" (2), \"made-up-model-y\" (1)"), "{line}");
        assert_eq!(b.report(), None, "counts start again after a report");
    }

    #[test]
    fn many_names_are_counted_with_bounded_memory() {
        let b = Book::open(None, true).unwrap();
        let mut spans: Vec<Span> = (0..MAX_NAMES + 50).map(|i| call(&format!("m{i}-{}", "x".repeat(300)), 1, 1)).collect();
        b.settle(&mut spans);
        assert_eq!(b.unpriced.lock().unwrap().len(), MAX_NAMES + 1);
        assert!(b.unpriced.lock().unwrap().keys().flatten().all(|k| k.len() <= MAX_NAME));
        let line = b.report().unwrap();
        assert!(line.contains(&format!("no price for {} span(s)", MAX_NAMES + 50)) && line.contains("and more names"), "{line}");
    }

    #[test]
    fn a_file_over_the_box_is_read_again_when_it_changes() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("prices.json");
        std::fs::write(&f, r#"{"perMillionTokens": {"my-model": {"input": 1, "output": 2}, "claude-sonnet-4-5": {"input": 1, "output": 1}}}"#).unwrap();
        let b = Book::open(Some(f.clone()), true).unwrap();
        let n = builtin().len() + 1;
        assert_eq!(b.table().len(), n);
        let mut s = [call("my-model-2026-01-01", 1_000_000, 1_000_000), call("claude-sonnet-4-5", 1_000_000, 0)];
        b.settle(&mut s);
        assert_eq!((s[0].cost, s[1].cost), (Some(3.0), Some(1.0)), "the file wins over the box");
        assert_eq!(b.reload(), Ok(None), "no change");
        // A half-written file: an error, once; the table before stays.
        std::fs::write(&f, r#"{"perMillionTokens": {"my-model": {"inp"#).unwrap();
        assert!(b.reload().unwrap_err().contains("prices.json"));
        assert_eq!(b.reload(), Ok(None));
        assert_eq!(b.table().len(), n);
        std::fs::write(&f, r#"{"perMillionTokens": {"my-model": {"input": 10, "output": 20}}}"#).unwrap();
        assert_eq!(b.reload(), Ok(Some(builtin().len() + 1)));
        let mut s = [call("my-model", 1_000_000, 1_000_000)];
        b.settle(&mut s);
        assert_eq!(s[0].cost, Some(30.0));
        // No table in the box: the file only.
        let only = Book::open(Some(f.clone()), false).unwrap();
        assert_eq!(only.table().len(), 1);
        assert!(Book::open(Some(dir.path().join("none.json")), true).is_err());
    }

    #[test]
    fn a_span_that_is_not_a_model_call_takes_its_own_cost() {
        let span = |kind: &str, attrs: Value| {
            let mut s = Span::new("t", "s", kind, 1);
            s.attributes = Some(attrs);
            own_cost(&mut s);
            (s.cost, s.attributes.unwrap())
        };
        // A tool's own cost, in either convention: taken, and out of the attributes.
        assert_eq!(span("tool_call", json!({"gen_ai.usage.cost": 0.002, "q": 1})), (Some(0.002), json!({"q": 1})));
        assert_eq!(span("retrieval", json!({"llm.cost.total": "0.5"})), (Some(0.5), json!({})));
        // OpenInference RETRIEVER and RERANKER spans (kinds `retriever`, `reranker`).
        assert_eq!(span("retriever", json!({"llm.cost.total": 0.003})), (Some(0.003), json!({})));
        assert_eq!(span("reranker", json!({"llm.cost.total": 0.001})), (Some(0.001), json!({})));
        assert_eq!(span("chain", json!({"llm.cost.total": 0.004})), (None, json!({"llm.cost.total": 0.004})));
        // magpie.cost on any kind; it wins over the others.
        assert_eq!(span("http_call", json!({"magpie.cost": 1.25})), (Some(1.25), json!({})));
        assert_eq!(span("tool_call", json!({"magpie.cost": 1, "gen_ai.usage.cost": 2})), (Some(1.0), json!({"gen_ai.usage.cost": 2})));
        // An agent reports the sum of the calls under it: not taken.
        assert_eq!(span("agent_run", json!({"gen_ai.usage.cost": 3})), (None, json!({"gen_ai.usage.cost": 3})));
        // Not a cost: left where it is.
        for bad in [json!(-1), json!(2e10), json!("a lot"), json!(null), json!([1])] {
            assert_eq!(span("tool_call", json!({"magpie.cost": bad})), (None, json!({"magpie.cost": bad})));
        }
        // A span with a cost keeps it.
        let mut s = Span::new("t", "s", "tool_call", 1);
        (s.cost, s.attributes) = (Some(9.0), Some(json!({"magpie.cost": 1})));
        own_cost(&mut s);
        assert_eq!(s.cost, Some(9.0));
    }
}
