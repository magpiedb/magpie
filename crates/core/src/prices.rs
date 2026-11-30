//! A price table: what the tokens of each model cost. Given to the store when it opens (`Options::prices`).
//!
//! With a table, `write` and `upsert` compute the cost of a span that has a model and tokens and comes with no
//! cost (`Span::settle_cost`). The cost is computed once, at write time, and stored with the span (with
//! `cost_computed: true`): a new table changes the cost of new spans only, never of stored ones. A span that comes
//! with a cost keeps it. A model that is not in the table gets no cost: the store never guesses a price.
//!
//! No price list comes with Magpie: prices change, and they differ by contract. Take them from the price page of
//! each provider.
//!
//! JSON: dollars per one million tokens, as the price pages give them, by the exact model name of the spans.
//!
//! ```json
//! {"perMillionTokens": {
//!   "made-up-large": {"input": 3, "output": 15, "cacheRead": 0.3, "cacheWrite": 3.75},
//!   "made-up-small": {"input": 0.25, "output": 1.25}
//! }}
//! ```
//!
//! `cacheRead` and `cacheWrite` are the prices of the input tokens read from and written to the provider's cache.
//! Left out, each is the `input` price: a cached token is an input token.
//!
//! The math is in whole numbers. A price is kept as pico-dollars per token (dollars per million tokens times 1e6),
//! so it can have at most 6 decimals. Each of the two parts of a cost is rounded to whole nano-dollars on its own
//! (half up), and the cost is their sum. The span then holds them in dollars, like a cost that came with it
//! (`Span::settle_cost` says how exact that is).

use std::collections::HashMap;
use std::sync::Arc;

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

/// A price table (prices.rs). Read it from JSON: `serde_json::from_str::<Prices>(text)`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Prices(Arc<HashMap<String, Price>>);

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PricesJson {
    per_million_tokens: HashMap<String, PriceJson>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PriceJson {
    input: f64,
    output: f64,
    #[serde(default)]
    cache_read: Option<f64>,
    #[serde(default)]
    cache_write: Option<f64>,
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

impl<'de> Deserialize<'de> for Prices {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Prices, D::Error> {
        let raw = PricesJson::deserialize(d)?;
        let mut models = HashMap::with_capacity(raw.per_million_tokens.len());
        for (model, p) in raw.per_million_tokens {
            if model.is_empty() {
                return Err(serde::de::Error::custom("price table: a model name is empty"));
            }
            let price = (|| {
                let input = pico(&model, "input", p.input)?;
                Ok(Price {
                    input,
                    output: pico(&model, "output", p.output)?,
                    cache_read: p.cache_read.map_or(Ok(input), |x| pico(&model, "cacheRead", x))?,
                    cache_write: p.cache_write.map_or(Ok(input), |x| pico(&model, "cacheWrite", x))?,
                })
            })()
            .map_err(|e: String| serde::de::Error::custom(e))?;
            models.insert(model, price);
        }
        Ok(Prices(Arc::new(models)))
    }
}

impl Prices {
    /// Models in the table.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The (input cost, output cost) of the tokens of a span, in nano-dollars. None: the span has no model, its
    /// model is not in the table, it has no tokens at all (nothing was reported: no cost, not a cost of 0), or a
    /// part does not fit 64 bits (`Span::settle_cost` drops a cost above the largest one).
    ///
    /// input cost = (input - cache read - cache write) x input price + cache read x its price + cache write x its
    /// price. output cost = output x output price (reasoning tokens are output tokens).
    pub(crate) fn cost(&self, s: &Span) -> Option<(u64, u64)> {
        let p = self.0.get(s.model.as_deref()?)?;
        if s.input_tokens == 0 && s.output_tokens == 0 {
            return None;
        }
        // A span with more cached tokens than input tokens is refused later (`Span::validate`).
        let plain = s.input_tokens.saturating_sub(s.cache_read_tokens).saturating_sub(s.cache_write_tokens);
        let x = |tokens: u64, price: u64| tokens as u128 * price as u128; // fits: 64 bits times 64 bits
        let nanos = |pico: u128| (pico + 500) / 1000;
        let input = nanos(x(plain, p.input).checked_add(x(s.cache_read_tokens, p.cache_read))?.checked_add(x(s.cache_write_tokens, p.cache_write))?);
        let output = nanos(x(s.output_tokens, p.output));
        Some((u64::try_from(input).ok()?, u64::try_from(output).ok()?))
    }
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
        // Prices with decimals that a float does not hold exactly are whole pico-dollars all the same.
        let t: Prices = serde_json::from_str(r#"{"perMillionTokens": {"m": {"input": 0.1, "output": 123456.789012, "cacheRead": 0.01875}}}"#).unwrap();
        assert_eq!(t.0["m"], Price { input: 100_000, output: 123_456_789_012, cache_read: 18_750, cache_write: 100_000 });
        assert!(serde_json::from_str::<Prices>(r#"{"perMillionTokens": {}}"#).unwrap().is_empty());
    }
}
