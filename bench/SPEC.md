# Benchmark contract

Every engine gets the same data, the same 8 queries, the same checks. A number without a passed check is not a result.

## Data

`node bench/gen.mjs <profile>` writes `data/<profile>/spans.ndjson` and `data/<profile>/truth.json`. Deterministic.

| profile | use | size |
|---|---|---|
| `dev` | build and debug a harness | 1,331 spans, 3 MB |
| `small` | spans about 1 KB, like the Mastra spans measured in proof P1 | see truth.json |
| `heavy` | spans about 50 KB, like Braintrust says in public | see truth.json |

One line = one span:
`traceId, userId, spanId, parentSpanId, name, spanType, model, startedAt (ms), endedAt (ms), inputTokens, outputTokens, error, input, output`

- `spanType` is `agent_run` (root, one per trace), `model_generation`, or `tool_call`.
- `input` and `output` are plain text, lowercase a-z words and a little punctuation.
- Needle words (`truth.needles`) never occur in the normal vocabulary.

## Queries

"Contains word W" means: W is a whole word in `input` OR in `output`. "Newest" means `startedAt` descending, ties by id ascending.
Parameters are in `truth.params` and `truth.needles`. Do not hardcode them.

| id | question | must equal |
|---|---|---|
| Q1 | count of spans that contain word `RARE` | `q1_rare_spans` |
| Q2 | the 50 newest `spanId` that contain word `COMMON` | `q2_newest50` (same order) |
| Q3 | count of spans that contain the exact phrase `PHRASE` (the `DECOY` word order must not match) | `q3_phrase_spans` |
| Q4 | for each `q4_traces[i].traceId`: all spans of the trace WITH full `input` and `output` read into the client | span count `q4_traces[i].spans`; report median time per trace |
| Q5 | the 50 newest `traceId` whose root span has `userId = Q5_USER` | `q5_newest50` |
| Q6 | `sum(inputTokens + outputTokens)` per `model`, for `model_generation` spans with `startedAt >= AGG_FROM` | `q6_tokens_by_model` |
| Q7 | traces that have a `tool_call` span with `error` not null AND a `model_generation` span with `model = Q7_MODEL`: the count, and the 50 newest `traceId` (by root `startedAt`) | `q7_traces`, `q7_newest50` |
| Q8 | count of spans that contain word `COMMON` AND `spanType = 'tool_call'` AND `startedAt >= AGG_FROM` | `q8_spans` |

## Protocol

Each harness lives in `bench/<engine>/` and has one entry: `bench/<engine>/run.sh <profile> [variant]`. It does:

1. **Ingest** from the ndjson file into an empty store. Timed from first byte read until the data is durable AND every index is built (include optimize, merge, index build). Report `ingest_seconds` and `disk_bytes` (the store's real size on disk).
2. **Query** in a NEW process (or after a server restart): for each query, run it 8 times. Run 1 is `cold_ms`. Runs 2 to 8 are `warm_ms` (keep all 7 values). Time the full round trip that a client sees, results decoded in the client.
3. **Check** each result against `truth.json`. Set `ok: false` and say why if it does not match. Never drop a failed query from the output.
4. Write `results/<engine>-<variant>-<profile>.json`:

```json
{ "engine": "duckdb", "variant": "mastra", "profile": "small", "version": "1.5.2",
  "settings": "anything not default, and why",
  "ingest_seconds": 0, "ingest_spans_per_sec": 0, "disk_bytes": 0, "raw_bytes": 0,
  "queries": { "Q1": { "ok": true, "cold_ms": 0, "warm_ms": [0,0,0,0,0,0,0], "note": "" } } }
```

## Rules

- Release builds and production settings. If a setting is not the default, write it in `settings` and say why.
- One writer, one query at a time. No query concurrency in this round.
- The OS file cache is NOT cleared between runs (no sudo). So `cold_ms` means "new process, OS cache may be warm". Say so in notes.
- Do not run two timed benchmarks at the same time on this machine. Timed runs are done one after the other by the main session.
- Docker Desktop has 8.3 GB RAM. Name containers `tracestore-<engine>`. Stop them when you finish.
- A harness that cannot answer a query marks it `"ok": false, "note": "not supported: ..."`. That is a finding, not a failure.
