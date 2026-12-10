# The price table in the box

`default.json` is the price table that `magpie-server` uses when it starts (built into the binary). A span with a
model and tokens and no cost gets its cost from it, when the span is written. `--prices <file>` adds models or
changes prices on top of it; `--no-builtin-prices` turns it off.

## The format

The JSON of `magpiedb::Prices` (`crates/core/src/prices.rs` has every rule and a test for each):

```json
{"perMillionTokens": {
  "model-a": {"input": 3, "output": 15, "cacheRead": 0.3, "cacheWrite": 3.75,
              "source": "https://example.com/pricing", "checked": "2026-12-10"},
  "model-b": {"input": 2, "output": 10, "above": {"inputTokens": 272000, "input": 4, "output": 15}},
  "model-c": [{"input": 0.75, "output": 3.75}, {"from": "2027-01-01", "input": 1.5, "output": 7.5}]
}}
```

| Field | Meaning |
|---|---|
| `input`, `output` | US dollars per million tokens (at most 6 decimals) |
| `cacheRead`, `cacheWrite` | the price of input tokens read from or written to the provider's cache; left out: `input` |
| `above` | a call with MORE than `inputTokens` input tokens costs these prices, the whole call (long context) |
| a list with `from` | prices that change on a day (UTC): the span's start time picks the price |
| `source`, `checked` | the page the price was read on, and the day it was read (`YYYY-MM-DD`) |

A model name matches the name of the table, or the same name with a date or version at the end, a cloud prefix or
a path (`claude-sonnet-4-5-20250929`, `us.anthropic.claude-sonnet-4-5-20250929-v1:0`, `claude-sonnet-4-5@20250929`,
`openai/gpt-6.2-sol`): `Prices::find`. Never a part of a name: `gpt-6.2-sol-mini` is not `gpt-6.2-sol`.

What the table holds: the list price of each provider's own API, standard tier, global endpoint. Not batch, flex,
fast or regional prices, not a contract price. Anthropic `cacheWrite` is the 5-minute cache write; OpenAI
`cacheWrite` is the 30-minute cache write; Google has no cache write price for implicit caching (`input`).

## Keep it current

1. Run `python3 crates/server/prices/check.py` (no network): it checks the file and lists every price older than 30
   days. `--days N` sets the age.
2. Open each `source` page it lists. Change the prices that changed, add the new models, and set `checked` to today
   on every price you read again. A price that changes on a known day gets a list with `from`.
3. Optional: `python3 crates/server/prices/check.py --compare <file>` compares with another table in the same
   format (for example one a colleague made) and lists the differences. A difference is a hint to read the page,
   never a price to copy.
4. Run `cargo test --release -p magpie-server --test prices`, commit with the pages and the day in the message.

A server that runs keeps its table until a restart: the table in the box changes with a new release. A price that
must change at once goes into the `--prices` file: the server reads it again within 2 seconds of a change (a bad file
is logged and the table before stays in use).
