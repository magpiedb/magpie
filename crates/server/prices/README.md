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

A model name matches the name of the table in any case, or the same name in the form of a gateway or a cloud
(`Prices::find`, every form with a test):

| Form | Examples |
|---|---|
| a date or a version at the end | `-20250929`, `-2024-08-06`, `-v1:0`, `@20250929`, `-001` |
| a path or a provider prefix | `openai/`, LiteLLM's `bedrock/converse/`, a Bedrock ARN, a Vertex AI path |
| a Bedrock region and vendor | `us.anthropic.` |
| a version with a dot | OpenRouter's `anthropic/claude-sonnet-4.5` |
| an OpenRouter variant that keeps the base price | `:exacto`, `:online` |

These get no price from the table:

- a part of a name: `gpt-6.2-sol-mini` is not `gpt-6.2-sol`
- a fine-tuned model (`ft:...`)
- an OpenRouter variant with its own price (`:free`, `:batch`, `:thinking`) or another tier (`:nitro`, `:floor`)
- a shut-down snapshot with another price than its family (`NOT_THE_FAMILY` in `prices.rs`: `gpt-4o-2024-05-13`)

## The models

Every text model that a chat or responses app calls, from the three pages (read 2026-12-10):

| Provider | Models | Source |
|---|---|---|
| Anthropic (21) | `claude-fable-5`, `claude-fable-5-1`, `claude-fable-5-2`, `claude-haiku-4-5`, `claude-haiku-5-5`, `claude-mythos-5`, `claude-mythos-5-1`, `claude-mythos-5-2`, `claude-opus-4`, `claude-opus-4-1`, `claude-opus-4-5`, `claude-opus-4-6`, `claude-opus-4-7`, `claude-opus-4-8`, `claude-opus-5`, `claude-opus-5-5`, `claude-sonnet-4`, `claude-sonnet-4-5`, `claude-sonnet-4-6`, `claude-sonnet-5`, `claude-sonnet-5-5` | [platform.claude.com/docs/en/about-claude/pricing](https://platform.claude.com/docs/en/about-claude/pricing) |
| OpenAI (32) | `chat-latest`, `gpt-4.1`, `gpt-4.1-mini`, `gpt-4o`, `gpt-4o-mini`, `gpt-5`, `gpt-5-mini`, `gpt-5-nano`, `gpt-5-pro`, `gpt-5-search-api`, `gpt-5.1`, `gpt-5.2`, `gpt-5.2-pro`, `gpt-5.3-codex`, `gpt-5.4`, `gpt-5.4-mini`, `gpt-5.4-nano`, `gpt-5.4-pro`, `gpt-5.5`, `gpt-5.5-pro`, `gpt-5.6-luna`, `gpt-5.6-sol`, `gpt-5.6-terra`, `gpt-6-astra`, `gpt-6-luna`, `gpt-6-sol`, `gpt-6.1-sol`, `gpt-6.1-terra`, `gpt-6.2-astra`, `gpt-6.2-sol`, `o3`, `o3-pro` | [developers.openai.com/api/docs/pricing](https://developers.openai.com/api/docs/pricing) |
| Google (12) | `gemini-2.5-flash-lite`, `gemini-3-flash-preview`, `gemini-3.1-flash-lite`, `gemini-3.1-pro-preview`, `gemini-3.1-pro-preview-customtools`, `gemini-3.5-flash-lite`, `gemini-3.6-flash`, `gemini-3.8-flash`, `gemini-4-argon`, `gemini-4-carbon`, `gemini-4-hydrogen`, `gemini-4-neon` | [ai.google.dev/gemini-api/docs/pricing](https://ai.google.dev/gemini-api/docs/pricing) |

Left out on purpose:

- audio, realtime, image, video, speech, transcription and embedding models: their tokens have other prices that a span
  does not tell apart
- models behind special access (`gpt-6-cyber`, `-healthcare`, `-law`, Rosalind), and Gemini Robotics and Decision models
- Gemma (no paid price on the page), and older models that are not on the pages any more

A new model on a page: add it, and add its name and its neighbours to the test `pricing.rs`
`the_models_of_the_source_pages_and_their_neighbours` (a new name must not take an old name's price).

The table holds the list price of each provider's own API, standard tier, global endpoint. It has no batch, flex, fast
or regional prices, no fee of a gateway and no contract price.

| Provider | `cacheWrite` is |
|---|---|
| Anthropic | the 5-minute cache write |
| OpenAI | the 30-minute cache write |
| Google | no cache write price for implicit caching (`input`) |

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
