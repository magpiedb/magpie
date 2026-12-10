//! A price table: what the tokens of each model cost. Given to the store when it opens (`Options::prices`).
//!
//! With a table, `write` and `upsert` compute the cost of a span that has a model and tokens and comes with no
//! cost (`Span::settle_cost`). The cost is computed once, at write time, and stored with the span (with
//! `cost_computed: true`): a new table changes the cost of new spans only, never of stored ones. A span that comes
//! with a cost keeps it. A model that is not in the table gets no cost: the store never guesses a price.
//!
//! The store looks a model up by its EXACT name. `Prices::find` also takes the names a provider or a cloud gives the
//! same model (a date suffix, a Bedrock or Vertex form, a path); `magpie-server` prices with it (`Prices::settle`).
//!
//! The library ships no price list (`magpie-server` has one in the box: `crates/server/prices/`). Prices change, and
//! they differ by contract.
//!
//! JSON: dollars per one million tokens, as the price pages give them.
//!
//! ```json
//! {"perMillionTokens": {
//!   "made-up-large": {"input": 3, "output": 15, "cacheRead": 0.3, "cacheWrite": 3.75},
//!   "made-up-small": {"input": 0.25, "output": 1.25},
//!   "made-up-long": {"input": 2, "output": 10, "above": {"inputTokens": 272000, "input": 4, "output": 15}},
//!   "made-up-new": [
//!     {"input": 0.75, "output": 3.75},
//!     {"from": "2027-01-01", "input": 1.5, "output": 7.5}
//!   ]
//! }}
//! ```
//!
//! - `cacheRead` and `cacheWrite` are the prices of the input tokens read from and written to the provider's cache.
//!   Left out, each is the `input` price: a cached token is an input token.
//! - `above`: a call with MORE than `inputTokens` input tokens (the cached ones too) is priced at these prices, the
//!   whole call (the long-context price of a provider). Its `cacheRead` and `cacheWrite` left out: its `input`.
//! - A list: prices that change on a date. `from` is a day (UTC, `YYYY-MM-DD`); the prices hold from its start. The
//!   entry with the latest `from` at or before the span's `started_at` prices the span; an entry with no `from`
//!   holds from the start of time (at most one). A span from before every `from` gets no cost.
//! - `source` (a link) and `checked` (the day the price was read there, `YYYY-MM-DD`) are notes for a reader, with no
//!   effect. `about` at the top: a note on the whole table.
//!
//! The math is in whole numbers. A price is kept as pico-dollars per token (dollars per million tokens times 1e6),
//! so it can have at most 6 decimals. Each of the two parts of a cost is rounded to whole nano-dollars on its own
//! (half up), and the cost is their sum. The span then holds them in dollars, like a cost that came with it
//! (`Span::settle_cost` says how exact that is).

use std::collections::HashMap;
use std::sync::Arc;

use serde::de::{MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer};

use crate::Span;

/// The largest price: 1e9 dollars per million tokens. Its pico-dollars per token fit 64 bits with room to spare.
const MAX_PRICE: f64 = 1e9;
/// Pico-dollars per token.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Price {
    input: u64,
    output: u64,
    cache_read: u64,
    cache_write: u64,
}

/// The prices of a model from one day on.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Period {
    /// ms since 1970 (UTC); `i64::MIN`: from the start of time.
    from: i64,
    base: Price,
    /// More than this many input tokens: these prices, for the whole call.
    above: Option<(u64, Price)>,
}

/// A price table (prices.rs). Read it from JSON: `serde_json::from_str::<Prices>(text)`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Prices(Arc<HashMap<String, Vec<Period>>>, Arc<HashMap<String, String>>);

impl Prices {
    /// The table, and its names in lower case for `find` (a name in capitals in a file is found in any case).
    /// Two names that differ only in case: the one in lower case, else the first in byte order, is the one that
    /// `find` gives for a third way of writing it; the exact name always finds itself.
    fn new(models: HashMap<String, Vec<Period>>) -> Prices {
        let mut lower: HashMap<String, String> = HashMap::with_capacity(models.len());
        for k in models.keys() {
            let l = k.to_ascii_lowercase();
            match lower.get(&l) {
                Some(old) if *old == l || (*k != l && old < k) => {}
                _ => {
                    lower.insert(l, k.clone());
                }
            }
        }
        Prices(Arc::new(models), Arc::new(lower))
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PricesJson {
    #[serde(default)]
    #[allow(dead_code)] // a note for a reader
    about: Option<String>,
    per_million_tokens: HashMap<String, Entries>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PriceJson {
    #[serde(default)]
    from: Option<String>,
    input: f64,
    output: f64,
    #[serde(default)]
    cache_read: Option<f64>,
    #[serde(default)]
    cache_write: Option<f64>,
    #[serde(default)]
    above: Option<AboveJson>,
    #[serde(default)]
    #[allow(dead_code)] // a note for a reader
    source: Option<String>,
    #[serde(default)]
    checked: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AboveJson {
    input_tokens: u64,
    input: f64,
    output: f64,
    #[serde(default)]
    cache_read: Option<f64>,
    #[serde(default)]
    cache_write: Option<f64>,
}

/// One price object, or a list of them (prices that change on a date).
struct Entries(Vec<PriceJson>);

impl<'de> Deserialize<'de> for Entries {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Entries, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Entries;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a price object, or a list of price objects with \"from\" dates")
            }
            fn visit_map<A: MapAccess<'de>>(self, m: A) -> Result<Entries, A::Error> {
                PriceJson::deserialize(serde::de::value::MapAccessDeserializer::new(m)).map(|p| Entries(vec![p]))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, s: A) -> Result<Entries, A::Error> {
                Vec::<PriceJson>::deserialize(serde::de::value::SeqAccessDeserializer::new(s)).map(Entries)
            }
        }
        d.deserialize_any(V)
    }
}

/// Dollars per million tokens -> pico-dollars per token.
fn pico(model: &str, name: &str, dollars: f64) -> Result<u64, String> {
    let x = dollars * 1e6;
    let r = x.round();
    if !dollars.is_finite() || !(0.0..=MAX_PRICE).contains(&dollars) {
        return Err(format!("price table: model {model:?}: {name} must be a number from 0 to {MAX_PRICE}, got {dollars}"));
    }
    // Not a whole number of pico-dollars (the product is off by a few bits of the float at most).
    if (x - r).abs() > 1e-6_f64.max(x * 1e-12) {
        return Err(format!("price table: model {model:?}: {name} can have at most 6 decimals (dollars per million tokens), got {dollars}"));
    }
    Ok(r as u64)
}

fn price(model: &str, input: f64, output: f64, cache_read: Option<f64>, cache_write: Option<f64>, at: &str) -> Result<Price, String> {
    let input_p = pico(model, &format!("{at}input"), input)?;
    Ok(Price {
        input: input_p,
        output: pico(model, &format!("{at}output"), output)?,
        cache_read: cache_read.map_or(Ok(input_p), |x| pico(model, &format!("{at}cacheRead"), x))?,
        cache_write: cache_write.map_or(Ok(input_p), |x| pico(model, &format!("{at}cacheWrite"), x))?,
    })
}

/// `YYYY-MM-DD` -> ms since 1970 at the start of that day (UTC). None: not such a day.
pub(crate) fn day_ms(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    let num = |r: std::ops::Range<usize>| s.get(r).filter(|p| p.bytes().all(|c| c.is_ascii_digit())).and_then(|p| p.parse::<i64>().ok());
    let (y, m, d) = (num(0..4)?, num(5..7)?, num(8..10)?);
    if !(1..=12).contains(&m) || d < 1 || d > days_in_month(y, m) {
        return None;
    }
    Some(days_from_civil(y, m, d) * 86_400_000)
}

fn days_in_month(y: i64, m: i64) -> i64 {
    match m {
        2 if (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Days since 1970-01-01 of a day of the proleptic Gregorian calendar (H. Hinnant's `days_from_civil`).
pub(crate) fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn periods(model: &str, entries: Vec<PriceJson>) -> Result<Vec<Period>, String> {
    if entries.is_empty() {
        return Err(format!("price table: model {model:?}: the list of prices is empty"));
    }
    let many = entries.len() > 1;
    let mut out = Vec::with_capacity(entries.len());
    for p in entries {
        if let Some(c) = &p.checked {
            day_ms(c).ok_or_else(|| format!("price table: model {model:?}: checked must be a day as YYYY-MM-DD"))?;
        }
        let from = match &p.from {
            None => i64::MIN,
            Some(f) => day_ms(f).ok_or_else(|| format!("price table: model {model:?}: from must be a day as YYYY-MM-DD"))?,
        };
        if !many && p.from.is_some() {
            return Err(format!("price table: model {model:?}: from is only for a list of prices (a price before that day is needed too, or no from)"));
        }
        let base = price(model, p.input, p.output, p.cache_read, p.cache_write, "")?;
        let above = match p.above {
            None => None,
            Some(a) => Some((a.input_tokens, price(model, a.input, a.output, a.cache_read, a.cache_write, "above.")?)),
        };
        out.push(Period { from, base, above });
    }
    out.sort_by_key(|p| p.from);
    if out.windows(2).any(|w| w[0].from == w[1].from) {
        return Err(format!("price table: model {model:?}: two prices with the same from (at most one with no from)"));
    }
    Ok(out)
}

impl<'de> Deserialize<'de> for Prices {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Prices, D::Error> {
        let raw = PricesJson::deserialize(d)?;
        let mut models = HashMap::with_capacity(raw.per_million_tokens.len());
        for (model, entries) in raw.per_million_tokens {
            if model.is_empty() {
                return Err(serde::de::Error::custom("price table: a model name is empty"));
            }
            let p = periods(&model, entries.0).map_err(serde::de::Error::custom)?;
            models.insert(model, p);
        }
        Ok(Prices::new(models))
    }
}

/// What `Prices::settle` did with a span.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Priced {
    /// The span came with a cost (or a part of it): kept as it came.
    Reported,
    /// The cost was computed from the table.
    Computed,
    /// No model, or no tokens: nothing to price.
    NoUsage,
    /// A model with tokens that the table has no price for (or no price on the span's day).
    NoPrice,
}

impl Prices {
    /// Models in the table.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// This table with the models of `over` added; a model in both has the prices of `over`. A name of `over` in
    /// another case (`GPT-X` over `gpt-x`) is the same model: it takes the place of the name of this table.
    pub fn with(&self, over: &Prices) -> Prices {
        let mut m = (*self.0).clone();
        m.retain(|k, _| !over.1.contains_key(&k.to_ascii_lowercase()));
        m.extend(over.0.iter().map(|(k, v)| (k.clone(), v.clone())));
        Prices::new(m)
    }

    /// The name in the table of a model as a span names it: the exact name if the table has it, else the first
    /// of these forms that the table has (each step from the one before; the table's names and the name are
    /// compared in lower case):
    /// - without the OpenRouter routing variants that keep the base price, `:exacto` and `:online` (not `:nitro`
    ///   or `:floor`, which can be billed at another tier, nor `:free`, `:batch`, `:thinking`, entries with their
    ///   own price);
    /// - the part after the last `/` (`openai/gpt-x`, `models/gemini-x`, LiteLLM's `bedrock/converse/...`, a
    ///   Bedrock ARN, a Vertex AI path);
    /// - without a cloud region and vendor in front (`us.anthropic.claude-x`, `global.anthropic.claude-x`);
    /// - with `-` for `.` (OpenRouter's `anthropic/claude-sonnet-4.5` is `claude-sonnet-4-5`);
    /// - without a version or date at the end: `:0`, `-v1`, `@20250929` or `@latest` (Vertex), `-2025-04-14`,
    ///   `-20250929`, `-latest`, `-001` (a stable version of Vertex AI).
    ///
    /// Never a part of a name: `gpt-x-mini` is not `gpt-x`. Never a fine-tuned model (`ft:...`): its price is
    /// not its base model's. A dated name whose price differs from its family's is in the table under its own
    /// name, and the exact name wins; one that no page prices any more gets no price (`NOT_THE_FAMILY`).
    pub fn find(&self, model: &str) -> Option<&str> {
        if let Some((k, _)) = self.0.get_key_value(model) {
            return Some(k);
        }
        let mut m = model.trim().to_ascii_lowercase();
        let look = |m: &str| self.1.get(m).map(String::as_str);
        if let Some(k) = look(&m) {
            return Some(k);
        }
        if m.starts_with("ft:") {
            return None;
        }
        while let Some(head) = m.strip_suffix(":exacto").or_else(|| m.strip_suffix(":online")) {
            m = head.to_string();
        }
        if let Some(i) = m.rfind('/') {
            m = m[i + 1..].to_string();
        }
        for region in ["global.", "us.", "eu.", "apac.", "jp.", "au.", "ca.", "us-gov."] {
            if let Some(rest) = m.strip_prefix(region) {
                m = rest.to_string();
                break;
            }
        }
        if let Some((vendor, rest)) = m.split_once('.') {
            if !vendor.is_empty() && vendor.bytes().all(|b| b.is_ascii_lowercase()) && !rest.is_empty() {
                m = rest.to_string();
            }
        }
        loop {
            if let Some(k) = look(&m) {
                return Some(k);
            }
            if m.contains('.') {
                if let Some(k) = look(&m.replace('.', "-")) {
                    return Some(k);
                }
            }
            if NOT_THE_FAMILY.contains(&m.as_str()) {
                return None;
            }
            let cut = strip_version(&m)?;
            m.truncate(cut);
        }
    }

    /// Prices a span as `magpie-server` does before it writes it: as the store does (`Span::settle_cost`), but the
    /// model is looked up with `find`. A span with a cost (or a part of it) keeps it.
    pub fn settle(&self, s: &mut Span) -> Priced {
        if s.cost.is_some() || s.input_cost.is_some() || s.output_cost.is_some() {
            return Priced::Reported;
        }
        let Some(model) = s.model.as_deref() else { return Priced::NoUsage };
        if s.input_tokens == 0 && s.output_tokens == 0 {
            return Priced::NoUsage;
        }
        let Some(key) = self.find(model) else { return Priced::NoPrice };
        let own = (key != model).then(|| std::mem::replace(&mut s.model, Some(key.to_owned())));
        s.settle_cost(Some(self));
        if let Some(own) = own {
            s.model = own;
        }
        if s.cost_computed {
            Priced::Computed
        } else {
            Priced::NoPrice
        }
    }

    /// The (input cost, output cost) of the tokens of a span, in nano-dollars. None: the span has no model, its
    /// model is not in the table (by its exact name), the table has no price on the span's day, it has no tokens at
    /// all (nothing was reported: no cost, not a cost of 0), or a part does not fit 64 bits (`Span::settle_cost`
    /// drops a cost above the largest one).
    ///
    /// input cost = (input - cache read - cache write) x input price + cache read x its price + cache write x its
    /// price. output cost = output x output price (reasoning tokens are output tokens).
    pub(crate) fn cost(&self, s: &Span) -> Option<(u64, u64)> {
        let periods = self.0.get(s.model.as_deref()?)?;
        if s.input_tokens == 0 && s.output_tokens == 0 {
            return None;
        }
        let period = periods.iter().rev().find(|p| p.from <= s.started_at)?;
        let p = match period.above {
            Some((over, price)) if s.input_tokens > over => price,
            _ => period.base,
        };
        // A span with more cached tokens than input tokens is refused later (`Span::validate`).
        let plain = s.input_tokens.saturating_sub(s.cache_read_tokens).saturating_sub(s.cache_write_tokens);
        let x = |tokens: u64, price: u64| tokens as u128 * price as u128; // fits: 64 bits times 64 bits
        let nanos = |pico: u128| (pico + 500) / 1000;
        let input = nanos(x(plain, p.input).checked_add(x(s.cache_read_tokens, p.cache_read))?.checked_add(x(s.cache_write_tokens, p.cache_write))?);
        let output = nanos(x(s.output_tokens, p.output));
        Some((u64::try_from(input).ok()?, u64::try_from(output).ok()?))
    }
}

/// Dated names whose price is not their family's and that no source page prices any more (the provider shut them
/// down): `Prices::find` gives them no price, never the family's. A prices file that names one still prices it (the
/// exact name is looked up first). `gpt-4o-2024-05-13`: $5 / $15 on gateways (OpenRouter, Azure), `gpt-4o` $2.50 /
/// $10; OpenAI shut it down on 2026-10-23 (its deprecations page, read 2026-12-10).
const NOT_THE_FAMILY: &[&str] = &["gpt-4o-2024-05-13"];

/// Where a version or date suffix of a model name starts (see `Prices::find`), or None.
fn strip_version(m: &str) -> Option<usize> {
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    // Bedrock: `-v1:0`; the `:0` first, then the `-v1`.
    if let Some((head, tail)) = m.rsplit_once(':') {
        if digits(tail) && !head.is_empty() {
            return Some(head.len());
        }
    }
    if let Some((head, tail)) = m.rsplit_once('@') {
        if !head.is_empty() && (digits(tail) || tail == "latest" || tail == "default") {
            return Some(head.len());
        }
    }
    if let Some(head) = m.strip_suffix("-latest") {
        return (!head.is_empty()).then_some(head.len());
    }
    let (head, tail) = m.rsplit_once('-')?;
    if head.is_empty() {
        return None;
    }
    // -v1, -v2
    if tail.strip_prefix('v').is_some_and(digits) {
        return Some(head.len());
    }
    // -001: a stable version of a Gemini model on Vertex AI
    if tail.len() == 3 && digits(tail) {
        return Some(head.len());
    }
    // -20250929
    if tail.len() == 8 && digits(tail) && day_ms(&format!("{}-{}-{}", &tail[..4], &tail[4..6], &tail[6..])).is_some() {
        return Some(head.len());
    }
    // -2025-04-14: three parts
    let b = m.as_bytes();
    if m.len() > 11 && b[m.len() - 11] == b'-' && day_ms(&m[m.len() - 10..]).is_some() {
        return Some(m.len() - 11);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table() -> Prices {
        serde_json::from_str(
            r#"{"perMillionTokens": {
                "made-up-large": {"input": 3, "output": 15, "cacheRead": 0.3, "cacheWrite": 3.75},
                "made-up-small": {"input": 0.25, "output": 1.25},
                "made-up-tiny": {"input": 0.000001, "output": 0.000003, "cacheRead": 0}
            }}"#,
        )
        .unwrap()
    }

    fn span(model: &str, input: u64, read: u64, write: u64, output: u64) -> Span {
        let mut s = Span::new("t", "s", "model_generation", 0);
        s.model = Some(model.into());
        (s.input_tokens, s.cache_read_tokens, s.cache_write_tokens, s.output_tokens) = (input, read, write, output);
        s
    }

    #[test]
    fn cost_from_the_table() {
        let t = table();
        assert_eq!(t.len(), 3);
        // 1,000 input tokens of which 600 read from the cache and 100 written to it; 200 output tokens.
        // input: 300 x 3 + 600 x 0.3 + 100 x 3.75 = 1455 dollars per million = 1,455,000 nano-dollars.
        assert_eq!(t.cost(&span("made-up-large", 1000, 600, 100, 200)), Some((1_455_000, 3_000_000)));
        // No cache prices: the input price.
        assert_eq!(t.cost(&span("made-up-small", 1000, 600, 100, 200)), Some((250_000, 250_000)));
        // Half a nano-dollar and more rounds up, less rounds down: 1 pico-dollar per input token, 3 per output token.
        assert_eq!(t.cost(&span("made-up-tiny", 499, 0, 0, 0)), Some((0, 0)));
        assert_eq!(t.cost(&span("made-up-tiny", 500, 0, 0, 0)), Some((1, 0)));
        assert_eq!(t.cost(&span("made-up-tiny", 1500, 0, 0, 166)), Some((2, 0))); // 1.5 nano: up; 498 pico: down
        assert_eq!(t.cost(&span("made-up-tiny", 1500, 1500, 0, 167)), Some((0, 1))); // all read from the cache, free; 501 pico: up
        // Not in the table (names are exact), no model, no tokens: no cost.
        assert_eq!(t.cost(&span("Made-Up-Large", 10, 0, 0, 10)), None);
        assert_eq!(t.cost(&span("made-up", 10, 0, 0, 10)), None);
        assert_eq!(t.cost(&Span::new("t", "s", "tool_call", 0)), None);
        assert_eq!(t.cost(&span("made-up-large", 0, 0, 0, 0)), None);
        // Counts that no model has: the cost does not fit, so there is none.
        assert_eq!(t.cost(&span("made-up-large", u64::MAX, 0, 0, 0)), None);
        assert_eq!(t.cost(&span("made-up-tiny", u64::MAX, 0, 0, 0)), Some((18_446_744_073_709_552, 0)));
    }

    #[test]
    fn a_bad_table_is_refused() {
        let bad = |json: &str| serde_json::from_str::<Prices>(json).unwrap_err().to_string();
        assert!(bad(r#"{"perMillionTokens": {"m": {"input": 1}}}"#).contains("output"));
        assert!(bad(r#"{"perMillionTokens": {"m": {"input": -1, "output": 1}}}"#).contains("from 0 to"));
        assert!(bad(r#"{"perMillionTokens": {"m": {"input": 1, "output": 2e9}}}"#).contains("from 0 to"));
        assert!(bad(r#"{"perMillionTokens": {"m": {"input": 0.0000001, "output": 1}}}"#).contains("6 decimals"));
        assert!(bad(r#"{"perMillionTokens": {"m": {"input": 1, "output": 1, "cached": 1}}}"#).contains("unknown field"));
        assert!(bad(r#"{"perMillionTokens": {"": {"input": 1, "output": 1}}}"#).contains("empty"));
        assert!(bad(r#"{"models": {}}"#).contains("unknown field"));
        // Dates, lists and tiers.
        assert!(bad(r#"{"perMillionTokens": {"m": []}}"#).contains("empty"));
        assert!(bad(r#"{"perMillionTokens": {"m": {"from": "2027-01-01", "input": 1, "output": 1}}}"#).contains("only for a list"));
        assert!(bad(r#"{"perMillionTokens": {"m": [{"input": 1, "output": 1}, {"from": "2027-02-30", "input": 1, "output": 1}]}}"#).contains("YYYY-MM-DD"));
        assert!(bad(r#"{"perMillionTokens": {"m": [{"input": 1, "output": 1}, {"input": 2, "output": 2}]}}"#).contains("same from"));
        assert!(bad(r#"{"perMillionTokens": {"m": {"input": 1, "output": 1, "checked": "today"}}}"#).contains("YYYY-MM-DD"));
        assert!(bad(r#"{"perMillionTokens": {"m": {"input": 1, "output": 1, "above": {"input": 2, "output": 2}}}}"#).contains("inputTokens"));
        assert!(bad(r#"{"perMillionTokens": {"m": {"input": 1, "output": 1, "above": {"inputTokens": 5, "input": -2, "output": 2}}}}"#).contains("above.input"));
        assert!(bad(r#"{"perMillionTokens": {"m": "cheap"}}"#).contains("a price object"));
        // Prices with decimals that a float does not hold exactly are whole pico-dollars all the same.
        let t: Prices = serde_json::from_str(r#"{"perMillionTokens": {"m": {"input": 0.1, "output": 123456.789012, "cacheRead": 0.01875}}}"#).unwrap();
        assert_eq!(t.0["m"][0].base, Price { input: 100_000, output: 123_456_789_012, cache_read: 18_750, cache_write: 100_000 });
        assert!(serde_json::from_str::<Prices>(r#"{"perMillionTokens": {}}"#).unwrap().is_empty());
        // Notes are taken and change nothing.
        let t: Prices = serde_json::from_str(r#"{"about": "x", "perMillionTokens": {"m": {"input": 1, "output": 2, "source": "https://example.com", "checked": "2026-12-10"}}}"#).unwrap();
        assert_eq!(t.cost(&span("m", 1_000_000, 0, 0, 1_000_000)), Some((1_000_000_000, 2_000_000_000)));
    }

    #[test]
    fn prices_on_a_date_and_above_a_count() {
        let t: Prices = serde_json::from_str(
            r#"{"perMillionTokens": {
                "dated": [{"from": "2027-01-01", "input": 2, "output": 20}, {"input": 1, "output": 10}],
                "late": [{"from": "2026-06-01", "input": 1, "output": 1}, {"from": "2026-07-01", "input": 2, "output": 2}],
                "long": {"input": 1, "output": 10, "cacheRead": 0.1, "above": {"inputTokens": 1000, "input": 2, "output": 15}}
            }}"#,
        )
        .unwrap();
        let at = |model: &str, day: &str, input: u64, read: u64, output: u64| {
            let mut s = span(model, input, read, 0, output);
            s.started_at = day_ms(day).unwrap();
            t.cost(&s)
        };
        // The last ms of 2026 and the first of 2027.
        let mut s = span("dated", 1000, 0, 0, 1000);
        s.started_at = day_ms("2027-01-01").unwrap() - 1;
        assert_eq!(t.cost(&s), Some((1_000_000, 10_000_000)));
        s.started_at += 1;
        assert_eq!(t.cost(&s), Some((2_000_000, 20_000_000)));
        // Before the first `from`: no price.
        assert_eq!(at("late", "2026-05-31", 1000, 0, 0), None);
        assert_eq!(at("late", "2026-06-15", 1000, 0, 0), Some((1_000_000, 0)));
        assert_eq!(at("late", "2030-01-01", 1000, 0, 0), Some((2_000_000, 0)));
        // 1,000 input tokens: not more than the count. 1,001: the whole call at the higher price; its cache read
        // price is its input price.
        assert_eq!(at("long", "2026-01-01", 1000, 500, 100), Some((550_000, 1_000_000)));
        assert_eq!(at("long", "2026-01-01", 1001, 500, 100), Some((2_002_000, 1_500_000)));
    }

    #[test]
    fn names_of_a_model_that_find_takes() {
        let t: Prices = serde_json::from_str(
            r#"{"perMillionTokens": {
                "claude-sonnet-x": {"input": 3, "output": 15},
                "gpt-y": {"input": 1, "output": 2},
                "gpt-y-2026-01-01": {"input": 5, "output": 5},
                "gemini-z": {"input": 1, "output": 2},
                "model-v2": {"input": 1, "output": 2}
            }}"#,
        )
        .unwrap();
        for (name, want) in [
            ("claude-sonnet-x", Some("claude-sonnet-x")),
            ("claude-sonnet-x-20250929", Some("claude-sonnet-x")),
            ("Claude-Sonnet-X", Some("claude-sonnet-x")),
            ("anthropic.claude-sonnet-x-20250929-v1:0", Some("claude-sonnet-x")),
            ("us.anthropic.claude-sonnet-x-v1:0", Some("claude-sonnet-x")),
            ("global.anthropic.claude-sonnet-x", Some("claude-sonnet-x")),
            ("claude-sonnet-x@20250929", Some("claude-sonnet-x")),
            ("anthropic/claude-sonnet-x", Some("claude-sonnet-x")),
            ("gpt-y-2025-04-14", Some("gpt-y")),
            ("gpt-y-2026-01-01", Some("gpt-y-2026-01-01")), // its own price wins
            ("openai/gpt-y-latest", Some("gpt-y")),
            ("models/gemini-z", Some("gemini-z")),
            ("model-v2", Some("model-v2")),
            ("model-v2-20260101", Some("model-v2")),
            // Never a part of a name.
            ("gpt-y-mini", None),
            ("gpt-y-mini-2025-04-14", None),
            ("gpt", None),
            ("claude-sonnet-x-2025", None),
            ("-20250929", None),
            ("", None),
        ] {
            assert_eq!(t.find(name), want, "{name}");
        }
        let mut s = span("us.anthropic.claude-sonnet-x-20250929-v1:0", 1000, 0, 0, 1000);
        assert_eq!(t.settle(&mut s), Priced::Computed);
        assert_eq!((s.input_cost, s.output_cost, s.cost, s.cost_computed), (Some(0.003), Some(0.015), Some(0.018), true));
        assert_eq!(s.model.as_deref(), Some("us.anthropic.claude-sonnet-x-20250929-v1:0"), "the span keeps its own model name");
        let mut s = span("gpt-y-mini", 1000, 0, 0, 1000);
        assert_eq!(t.settle(&mut s), Priced::NoPrice);
        assert_eq!(s.cost, None);
        let mut s = span("gpt-y", 1000, 0, 0, 1000);
        s.cost = Some(0.5);
        assert_eq!(t.settle(&mut s), Priced::Reported);
        assert_eq!((s.cost, s.cost_computed), (Some(0.5), false));
        assert_eq!(t.settle(&mut span("gpt-y", 0, 0, 0, 0)), Priced::NoUsage);
        assert_eq!(t.settle(&mut Span::new("t", "s", "tool_call", 0)), Priced::NoUsage);
        // `with`: the second table wins.
        let over: Prices = serde_json::from_str(r#"{"perMillionTokens": {"gpt-y": {"input": 9, "output": 9}, "new": {"input": 1, "output": 1}}}"#).unwrap();
        let both = t.with(&over);
        assert_eq!((both.len(), both.0["gpt-y"][0].base.input), (6, 9_000_000));
    }

    #[test]
    fn names_that_gateways_send() {
        let t: Prices = serde_json::from_str(
            r#"{"perMillionTokens": {
                "claude-sonnet-x-5": {"input": 3, "output": 15},
                "gpt-y": {"input": 1, "output": 2},
                "gemini-z": {"input": 1, "output": 2},
                "My-Model": {"input": 1, "output": 2}
            }}"#,
        )
        .unwrap();
        for (name, want) in [
            // OpenRouter writes a version with a dot (https://openrouter.ai/docs/guides/routing/model-variants/overview).
            ("anthropic/claude-sonnet-x.5", Some("claude-sonnet-x-5")),
            ("openrouter/anthropic/claude-sonnet-x.5", Some("claude-sonnet-x-5")),
            // Its routing variants keep the base price (`:exacto`, `:online`); `:nitro` and `:floor` can be billed at
            // another tier, and `:free`, `:batch`, `:thinking` are entries with their own price: no price.
            ("openai/gpt-y:exacto", Some("gpt-y")),
            ("openai/gpt-y:online", Some("gpt-y")),
            ("openai/gpt-y:online:exacto", Some("gpt-y")),
            ("openai/gpt-y:nitro", None),
            ("openai/gpt-y:floor", None),
            ("openai/gpt-y:exacto:nitro", None),
            ("openai/gpt-y:free", None),
            ("openai/gpt-y:batch", None),
            ("openai/gpt-y:thinking", None),
            // Vertex AI and LiteLLM: a stable version `-001`, a path.
            ("gemini-z-001", Some("gemini-z")),
            ("vertex_ai/gemini-z-002", Some("gemini-z")),
            ("projects/p/locations/global/publishers/google/models/gemini-z-001", Some("gemini-z")),
            ("gemini/gemini-z", Some("gemini-z")),
            ("bedrock/converse/us.anthropic.claude-sonnet-x-5-20250929-v1:0", Some("claude-sonnet-x-5")),
            ("arn:aws:bedrock:us-east-1:123456789012:inference-profile/global.anthropic.claude-sonnet-x-5-v1:0", Some("claude-sonnet-x-5")),
            // A fine-tuned model has its own price: never its base model's.
            ("ft:gpt-y-2025-04-14:my-org:custom:9abc", None),
            ("ft:gpt-y:my-org::1234", None),
            // A key with capital letters, and a name in any case.
            ("my-model-20250929", Some("My-Model")),
            ("MY-MODEL", Some("My-Model")),
            ("openrouter/vendor/my-model:exacto", Some("My-Model")),
            // Never a part of a name, with dots or not.
            ("gpt-y.1", None),
            ("claude-sonnet-x.5-mini", None),
            ("gemini-z-0001", None),
            ("gemini-z-01", None),
        ] {
            assert_eq!(t.find(name), want, "{name}");
        }
        // A file key in another case takes the place of the table's: one model, the file's price.
        let over: Prices = serde_json::from_str(r#"{"perMillionTokens": {"GPT-Y": {"input": 9, "output": 9}}}"#).unwrap();
        let both = t.with(&over);
        assert_eq!((both.len(), both.find("gpt-y"), both.find("gpt-y-2026-01-01")), (4, Some("GPT-Y"), Some("GPT-Y")));
        // Two keys of one file in two cases: the exact one wins, the lower-case one for another case.
        let two: Prices = serde_json::from_str(r#"{"perMillionTokens": {"Ab-C": {"input": 1, "output": 1}, "ab-c": {"input": 2, "output": 2}}}"#).unwrap();
        assert_eq!((two.find("Ab-C"), two.find("ab-c"), two.find("AB-C-001")), (Some("Ab-C"), Some("ab-c"), Some("ab-c")));
        // A shut-down snapshot with its own price never gets its family's; a file that names it prices it.
        let fam: Prices = serde_json::from_str(r#"{"perMillionTokens": {"gpt-4o": {"input": 2.5, "output": 10}}}"#).unwrap();
        assert_eq!((fam.find("gpt-4o-2024-05-13"), fam.find("azure/gpt-4o-2024-05-13"), fam.find("gpt-4o-2024-08-06")), (None, None, Some("gpt-4o")));
        let own: Prices = serde_json::from_str(r#"{"perMillionTokens": {"gpt-4o-2024-05-13": {"input": 5, "output": 15}}}"#).unwrap();
        let both = fam.with(&own);
        assert_eq!((both.find("gpt-4o-2024-05-13"), both.find("openai/gpt-4o-2024-05-13")), (Some("gpt-4o-2024-05-13"), Some("gpt-4o-2024-05-13")));
    }

    #[test]
    fn days() {
        assert_eq!(day_ms("1970-01-01"), Some(0));
        assert_eq!(day_ms("2026-12-10"), Some(1_796_860_800_000));
        assert_eq!(day_ms("2024-02-29"), Some(1_709_164_800_000));
        for bad in ["2025-02-29", "2026-13-01", "2026-00-10", "2026-1-10", "2026-12-10T", "abcd-ef-gh", "+026-12-10"] {
            assert_eq!(day_ms(bad), None, "{bad}");
        }
    }
}
