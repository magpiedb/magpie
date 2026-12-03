# Benchmark contract

Every engine gets the same data, the same queries (Q1..Q8, and Q12..Q23 after the extra load), the same checks. A number without a passed check is not a result.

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

`node bench/extra.mjs <profile>` (after `gen.mjs`) writes `data/<profile>/extra.ndjson` and `data/<profile>/truth-extra.json` for Q12..Q23. It reads the base files and never changes them: `spans.ndjson` and `truth.json` stay byte for byte the files that every result in `results/` was made from. `node bench/extra-verify.mjs <profile>` checks `truth-extra.json` by brute force (loads both files as below, answers by full scans).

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

## Extra data (for Q12..Q23)

The base data has no sessions, environment, tags, attributes, cost or scores. `extra.ndjson` adds them; it has its own random seed.

- Enriched users: every 10th user by number (`user_0`, `user_10`, ...; dev: every user). All spans of their traces are in the file again, with the same ids, times, text and tokens, and these fields:
  - `sessionId` (every span): `s_<userId>_<day>`, day = floor(trace start / 86,400,000). One session per user and UTC day.
  - `environment` (every span): `prod` in 3 of 5 traces, else `staging` or `dev`.
  - `tags` (root span): `beta` in 30% of traces, `vip` in 10%. Other spans: `[]`.
  - `attributes` (root span): `{"env": <environment>}`. Other spans: `null`.
  - `cost` (model_generation spans, US dollars): `inputTokens x in price + outputTokens x out price`, prices in nano-dollars per token in `params.PRICES_NANOS_PER_TOKEN`. Other spans: `null`. Every cost is a whole number of nano-dollars.
- Late errors: 3% of these model_generation spans come a second time, later in the file, with `error` = `RateLimitError: 429 too many requests`.
- Scores: 30% of all traces (every user) get a score `quality` = (2k+1)/200, so 0.005 .. 0.995 and never 0.3, with `at` = root `endedAt` + 1 minute to 2.8 days. 20% of them get a second score line later in the file: a new value and a later `at`.

Lines, in this order: the enriched spans (trace by trace), the late span versions, the first scores, the second scores.

```
{"op":"span", <the 14 base fields>, "sessionId": "s_user_40_20757", "environment": "prod", "tags": ["beta"], "attributes": {"env": "prod"}, "cost": 0.0123}
{"op":"score", "traceId": "...", "name": "quality", "value": 0.735, "at": 1793470000000}
```

How a harness loads it:

1. Ingest `spans.ndjson` and run Q1..Q8 as before. The extra load does not change their answers (no text, time, model, token or trace changes), but run them before it, so that their times compare with earlier runs.
2. Load `extra.ndjson` in file order. A span line replaces the stored span with the same `traceId` and `spanId` (all fields; the span count does not change). A score line replaces the stored score with the same `traceId` and `name`. Time it like an ingest, from the first byte read until the data is durable and indexed: `extra.extra_seconds` in the result file, not part of `ingest_seconds`.
3. Run Q12..Q23 in a new process.

`truth-extra.json` has the parameters (`params`), the line counts (`extra`) and the answers.

## Checks Q12..Q23

Parameters are in `truth-extra.json` `params`. "Newest" as above; for traces, by trace start (the start of its earliest span). "Contains word W" as above. Costs are compared as integer nano-dollars: the sum of `round(cost x 10^9)`. An engine that adds dollars as floats must round each value first.

"The root span" and "the earliest span" of a trace: a span id stored twice with one start (copies that differ) gives the one that is least by Magpie's copy order (D140: its fields, then the first 200 characters of its input and output, then its export line). On `dev` every check gave the same answer after that rule as before (F66; the plain load writes each line of the data once with `write`, `live` replaces with `upsert`). Whether a data set has one span id twice with other content was not checked.

| id | question | must equal |
|---|---|---|
| Q12 | count of spans whose `input` or `output` contains the string `SUBSTRING` anywhere (also inside a word), and the 50 newest `spanId` | `q12_spans`, `q12_newest50`. `SUBSTRING` occurs only inside longer words: a word search for it finds 0 spans (`q12_word_spans`) |
| Q13 | sessions whose start (their earliest trace start) is in `[FROM, TO)`: the count, and the 50 newest by start (ties `sessionId` ascending), each `[sessionId, start, traces, first input, last output, tokens, costNanos, errors]` | `q13_sessions`, `q13_newest50` |
| Q14 | per `model`: n, p50, p95, p99 of `endedAt - startedAt` of `model_generation` spans with `startedAt >= FROM` (the Q6 spans) | `q14_duration_ms` |
| Q15 | traces whose root span has attribute `env = ENV` and tag `TAG`, and that have a span that contains word `WORD`: the count, and the 50 newest `traceId` | `q15_traces`, `q15_newest50` |
| Q16a | traces whose score `SCORE` is `< SCORE_BELOW`: the count, and the 50 newest `traceId` | `q16a_traces`, `q16a_newest50` |
| Q16b | for each day d = 0..6, `[FROM + d x DAY_MS, FROM + (d+1) x DAY_MS)`: the count of `SCORE` scores whose `at` is in the day, and their average (`null` if none) | `q16b_days` `[day start, count, average]`; average within 1e-9 |
| Q17 | the list of all traces, newest first, `PAGE_SIZE` per page, read with a cursor: pages `PAGES` | `q17_pages` (a page after the end is `[]`) |
| Q18 | per `userId`, the cost of spans with `startedAt >= FROM`: the 10 largest (ties `userId` ascending) | `q18_top10` `[[userId, costNanos], ...]` |
| Q19 | `model_generation` spans with `environment = ENV` and `FROM <= startedAt < TO`, per hour (start = floor(startedAt / HOUR_MS) x HOUR_MS): spans, failed spans (`error` not null), tokens (input + output), cost | `q19_hours` `[[hour start, spans, errors, tokens, costNanos], ...]`, the hours with a span, ascending |
| Q20 | traces that failed (a span has `error` not null) or whose cost (the sum over their spans) is `>= COST_MIN`, and that have no span of model `MODEL`: the count, and the 50 newest `traceId` | `q20_traces`, `q20_newest50`. `q20_parts` has the size of each part alone (failed, cost, with the model), for a harness that looks for its mistake |
| Q21a | a time series per model: `model_generation` spans with `FROM <= startedAt < TO` (7 days), per hour (as Q19) and per `model`: spans, cost | the first four columns of `q21_hours` `[[hour start, model, spans, costNanos, p95], ...]`: the pairs of hour and model with a span, by hour ascending, then `model` ascending |
| Q21b | the same rows, and for each the p95 of `endedAt - startedAt` of its spans | `q21_hours` |
| Q22 | a page of 50 search results with previews: the 50 newest spans that contain word `WORD`, each `[spanId, input preview, output preview]` | `q22_newest50`. Also given: `q22_spans`, the count of the spans with the word |
| Q23 | a page of 50 traces with previews: the 50 newest traces, each `[traceId, input preview, output preview]` | `q23_newest50` |

Details:
- Scores and spans count in their last version (the replace rule above).
- Q13: `traces` = traces of the session; `first input` = the first `PREVIEW_CHARS` characters of the root span `input` of its earliest trace (start, then `traceId` ascending); `last output` = the same of the root span `output` of its latest trace (start descending, then `traceId` ascending); `tokens`, `costNanos`, `errors` = sums over all spans of the session. The text is ASCII: characters = bytes.
- Q14: nearest rank: p is the value at rank ceil(p/100 x n), 1-based, of the n sorted durations. Exact integers.
- Q21: every `model_generation` span of the 7 days counts, from every user; only the enriched spans have a cost, the others add 0. The p95 by the rule of Q14, with the rank ceil(95 x n / 100) in whole numbers. One engine call for each of Q21a and Q21b: the cost and the p95 come in the same call. Two calls joined in the harness are `client_side`.
- Q17: page k+1 is fetched with the cursor that page k gives (the position after its last trace), not with an offset. Walk the list once, from page 1 until page 1000 or the end, to get the cursors. One timed run = fetching the 4 pages `PAGES`, each from its cursor. A page that has no cursor because the list ended before it is `[]` and is not fetched.
- Q20: `COST_MIN` is the middle one of the trace costs that are not 0 (made by `extra.mjs`). A trace with no cost has the cost 0. Only traces of the users with extra data have a cost, so the cost part alone is about 5% of the traces of `small` and `heavy`; most traces of the answer come from the failed part.
- Q22 and Q23 (ANU-71): a preview is the first `PREVIEW_CHARS` characters of a text (ASCII: characters = bytes). Q22: of the `input` and of the `output` of each span; ties on the start by `spanId` ascending, then `traceId` ascending. Q23: of the `input` and of the `output` of the root span of each trace; ties by `traceId` ascending. One timed run is one page: the 50 rows with their previews, in one engine call where the engine has one. The two checks are apart because the two pages can cost very different amounts: a page of spans reads 50 stored spans, which can sit in 50 different blocks of the stored text; a page of traces can come from one kept row per trace. The extra load does not change the text or the start of a span, so `extra.mjs` takes these rows from the base spans, with no random draw: `extra.ndjson` is the same file as before these checks, byte for byte.
- A timed run returns the whole answer of a check: for Q12 the count and the 50 ids, for Q13 the whole list, for Q16b all 7 days, for Q21 every row, for Q22 and Q23 the 50 rows with their previews.

## Protocol

Each harness lives in `bench/<engine>/` and has one entry: `bench/<engine>/run.sh <profile> [variant]`. It does:

1. **Ingest** from the ndjson file into an empty store, in its own folder (one per variant; nothing of the benchmark inside it). Timed from first byte read until the data is durable AND every index is built (include optimize, merge, index build, checkpoint, publication). Preparation that is not ingest (installing an extension, building a binary) comes before the timer. Report `ingest_seconds` and the disk sizes of the store (see "Disk" below).
2. **Query** in a NEW process (or after a server restart): for each query, run it 8 times. Run 1 is `cold_ms`. Runs 2 to 8 are `warm_ms` (keep all 7 values). Time the full round trip that a client sees, results decoded in the client: every engine call and all client work the answer needs (joins, sets, sorts, tie fetches, pagination, decoding, field mapping) is inside the timer; only the comparison with the truth is outside. Answer and intermediate-result caches are off, and the query process reads their settings back before the first timed query (`caches_checked`).
3. **Check** each result against `truth.json`. Set `ok: false` and say why if it does not match. Never drop a failed query from the output. A wrong answer, an error and a timeout are `status: "fail"`.
4. **Extra load** and Q12..Q23, as in "Extra data": load `extra.ndjson` into the same store (timed), then query, run and check in a NEW process like steps 2 and 3, against `truth-extra.json`.
5. Write `results/<engine>-<variant>-<profile>.json`:

```json
{ "engine": "duckdb", "variant": "fts-art", "profile": "small", "version": "DuckDB v2.0.1 ...",
  "settings": "anything not default, and why",
  "ingest_seconds": 0, "ingest_spans_per_sec": 0, "raw_bytes": 0,
  "durability": "disk-synced", "durability_note": "...", "caches_off": "...", "caches_checked": {},
  "disk_contract": "fair-disk-4",
  "disk_inventory": { "contract": "fair-disk-4", "headline_phase": "at-rest", "snapshots": [] },
  "disk_bytes": 0, "disk_bytes_legacy": "LEGACY, not comparable between engines: ...",
  "runtime": {}, "fair_run": { "run_id": "...", "config_sha256": "..." },
  "queries": { "Q1": { "ok": true, "status": "ok", "cold_ms": 0, "warm_ms": [0,0,0,0,0,0,0], "note": "" } } }
```

Older result files have only `disk_bytes` (and the first fair harness `disk_live_bytes`, `disk_store_bytes`): they keep their old labels.

## Disk

Three sizes, each on its own (`bench/fair-disk.mjs`, definitions in `bench/FAIR-RUN.md` "Disk"): `folder_file_bytes` (the lengths of every file under the store's folder, each inode once), `folder_allocated_bytes` (`du` of the same folder), `published_file_bytes` (the engine's live files, or an API figure with `published_exact: false`; `null` with a reason when not known). Each with its phase, roots, file count and a breakdown by kind (data, WAL, metadata, cache, logs, temp, trash, other). The sizes are only in the snapshots (`disk_inventory.snapshots`, the first is the headline). One state for every engine: the headline is `at-rest`: the load process has exited and a server is stopped cleanly (`bench/fair-disk.mjs rest` stops it and records the outcome; the manifest refuses a killed, crashed or OOM-killed server), then the folder is measured by `rest`; the live files (L) are read from the stopped store's own metadata, never from a list made before the stop. The queries then start fresh. A folder that changes while it is measured is incomplete. Every result file carries `fair_run` (the run id and config hash of its manifest). A size that is not known is `null`, never 0. `disk_bytes` is a legacy field: what it counts differs by engine. Compare engines only at one of the three sizes, and say which.

## Rules

- Release builds and production settings. If a setting is not the default, write it in `settings` and say why.
- One writer, one query at a time. No query concurrency in this round.
- The OS file cache is NOT cleared between runs (no sudo). So `cold_ms` means "new process, OS cache may be warm". Say so in notes.
- Do not run two timed benchmarks at the same time on this machine. Timed runs are done one after the other by the main session.
- Docker Desktop has 8.3 GB RAM. Every server container runs in one lane: the same memory and CPU limit for all (`bench/lane.sh`), with the labels of its run, and is removed only by the id its own `docker run` wrote to a cidfile (never by a name). A fair run uses one Docker daemon, frozen at its start (`bench/run-fair.sh`).
- A harness that cannot answer a query declares it on purpose: `"ok": false, "status": "unsupported", "note": "not supported: ..."`. That is a finding, not a failure, and only the queries listed in `ALLOWED_UNSUPPORTED` (`bench/fair-manifest.mjs`: LanceDB Q6) may be declared; never from the text of an error.
- The harness may combine and sort the results of a few engine calls (for example: two aggregates joined by hour, the top 10 of the user sums). Then set `"client_side": true` and say in `note` what the harness does; the report marks the time with `*`. It must not read the spans themselves to compute an answer (for example every duration for Q14): that is `not supported`.
- Q12..Q23 go in the same `queries` object (keys `Q12` .. `Q23`, with `Q16a` and `Q16b`, and `Q21a` and `Q21b`), and the extra load in `"extra": {"extra_seconds": 0, ...}`.
