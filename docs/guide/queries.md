# Queries

This page shows every kind of question you can ask Magpie, with a real answer for each. How many spans have the word "refund" in their prompt or their answer?

```sh
curl localhost:4318/v1/count -d '{"filter": {"text": {"words": "refund"}}}'
```

```json
{"count": 5}
```

- Every query is JSON. There is no query language as text: a saved view or an alert keeps the JSON.
- The server, the Node package and the Python package take the same JSON. The examples here use the server and `curl`. The [library calls](#the-same-queries-in-the-library) are at the end.
- The examples come from [`testdata/query-examples.json`](../../testdata/query-examples.json). The server, Node and Python tests run every example in that file and check each answer. The answers below were made again on 2026-12-04. They are formatted here, and cut to the main fields.
- Try the examples on your own traces: put in your own words, users and models. The server answers in one line. To read a long answer, use `curl -s` and add `| jq`.

## The sample data

The sample has 3 traces with 7 spans, and 15 scores. Times are small numbers (milliseconds after 1970), so the answers are easy to read.

| trace | spans | what is in it |
|---|---|---|
| `t1` | `r1` agent run, `m1` model call (`gpt-x`, 150 tokens, $0.0015), `tl1` tool call that failed (`timeout`) | user `u1`, session `s1`, tag `beta`, service `api`, environment `prod`; `tl1` has the attributes `{"user": {"plan": "pro"}, "retries": 2}` |
| `t2` | `r2` agent run, `m2` model call (`gpt-y`, 15 tokens, $0.0001) | user `u2` |
| `t3` | `r3` agent run (not ended), `tl3` tool call | user `u1` |

The texts: `r1` "please refund my order" / "refund policy applies"; `m1` "what is the refund policy" / "the refund policy is thirty days"; `m2` "policy refund"; `r3` "refund"; `tl3` "refund lookup"; `r2` "hello world"; `tl1` "lookup order" and a JSON text with Thai in it.

You need the sample only to get the same answers as on this page. Stop your own server first, because both use port 4318. The sample goes into a folder of its own, so your traces stay as they are:

```sh
curl -O https://raw.githubusercontent.com/magpiedb/magpie/main/testdata/sample.jsonl
magpie-server import --dir sample --format magpie sample.jsonl
magpie-server --dir sample
```

Leave the server open, and ask in a second terminal. To load the sample again, stop the server first: an import needs the store to itself.

## Routes

| route | body | answer |
|---|---|---|
| `POST /v1/search` | `{filter, sort, limit, cursor, previewChars}` | spans: `{"spans": [...], "nextCursor": c}` |
| `POST /v1/count` | `{filter}` | `{"count": n}` |
| `POST /v1/traces/find` | `{filter, root, anySpan, anyScore, sort, limit, cursor, previewChars}` | traces: `{"count": n, "traces": [...], "nextCursor": c}` |
| `POST /v1/aggregate` | `{filter, groupBy, thenBy, metrics, percentiles, sort, limit}` | `{"rows": [...]}` |
| `GET /v1/traces/:id` | | every span of a trace, with its text |
| `GET /v1/traces/:id/spans?limit=&cursor=` | | the spans of a trace without their text, in pages |
| `GET /v1/traces/:id/spans/:spanId` | | one span |
| `POST /v1/sessions/find`, `GET /v1/sessions/:id` | | sessions |
| `POST /v1/scores`, `GET /v1/traces/:id/scores`, `POST /v1/scores/aggregate` | | scores |
| `POST /v1/export`, `POST /v1/export/scores` | `{filter}`, `{from, to}` | JSON Lines |

The full reference of every route and field: [`crates/server/docs/reference.md`, "Query API"](../../crates/server/docs/reference.md#query-api).

## Find text

`text` looks in the `input` and the `output` of a span. Use `inputText` or `outputText` to search only that field. For model replies, put `"kind": "model_generation"` and `"outputText": {"phrase": "thirty days"}` in the same span filter. Deletes refuse these two text filters. Each supports the same four kinds of search as `text`.

**`words`**: every word, in any order. The newest spans come first (`sort: "newest"` is the default).

```sh
curl localhost:4318/v1/search -d '{
  "filter": {"text": {"words": "refund"}},
  "limit": 3
}'
```

```json
{
  "spans": [
    {"traceId": "t3", "spanId": "tl3", "startedAt": 3100},
    {"traceId": "t3", "spanId": "r3", "startedAt": 3000},
    {"traceId": "t2", "spanId": "m2", "startedAt": 2100}
  ],
  "nextCursor": "eyJsaXN0Ijoic3BhbnMi..."
}
```

A row has the ids and the time, not the text. Add `"previewChars": 80` next to `limit` to get the first 80 characters of the input and the output too. `nextCursor` (cut here) gives [the next page](#pages-and-cursors).

**`phrase`**: the words next to each other, in this order. `m2` has "policy refund", so it is not found.

```sh
curl localhost:4318/v1/search -d '{"filter": {"text": {"phrase": "refund policy"}}}'
```

```json
{
  "spans": [
    {"traceId": "t1", "spanId": "m1", "startedAt": 1100},
    {"traceId": "t1", "spanId": "r1", "startedAt": 1000}
  ],
  "nextCursor": null
}
```

With `words`, each word can be in another place: `m2` is found too.

```sh
curl localhost:4318/v1/count -d '{"filter": {"text": {"words": "refund policy"}}}'
```

```json
{"count": 3}
```

**`contains`**: a piece inside a word, like SQL `LIKE '%efun%'`. Upper and lower case are the same.

```sh
curl localhost:4318/v1/count -d '{"filter": {"text": {"contains": "efun"}}}'
```

```json
{"count": 5}
```

With a space, the first piece is the end of a word and the last piece is the start of a word. `fund pol` is in "refund policy" (`r1`, `m1`), not in "policy refund" (`m2`):

```sh
curl localhost:4318/v1/count -d '{"filter": {"text": {"contains": "fund pol"}}}'
```

```json
{"count": 2}
```

**`prefix`**: whole words, and the last word may go on. `look` finds "lookup":

```sh
curl localhost:4318/v1/count -d '{"filter": {"text": {"prefix": "look"}}}'
```

```json
{"count": 2}
```

**Errors.** `text` does not look in the error message of a span. Use `errorText`, with the same four kinds. `tl1` failed with "timeout":

```sh
curl localhost:4318/v1/count -d '{"filter": {"errorText": {"words": "timeout"}}}'
```

```json
{"count": 1}
```

What a word is:

- Letters and digits with no space between them are found together, in their order: `e-mail` is `e` next to `mail`, and `user@example.com` is that address.
- Thai, Lao, Khmer and Burmese have no spaces between words, and Korean joins endings to words. Magpie finds a run of these characters as pairs of characters, so `words` and `phrase` do not find one character inside a longer run: `{"words": "반"}` does not find `반갑습니다`, but `{"contains": "반"}` does. Chinese and Japanese are found too.
- A word of up to 255 bytes (a hash, an id) is found. A word of 256 bytes or more stays in the stored text, but no text search finds it. A search of only such words gets `400` (`text has no searchable words`).
- Limits of `contains` and `prefix` (a short piece is slow; a text of several pieces whose pieces match more than 16,384 different words in one part of the store is refused, one piece alone is not): [limits.md](limits.md#text-search).

## Filter spans

A filter is a set of fields. Every field that you set must hold on the span.

| field | matches |
|---|---|
| `text`, `inputText`, `outputText`, `errorText` | text (above) |
| `traceId`, `kind`, `model`, `userId`, `sessionId`, `name`, `service`, `environment`, `tag` | the exact value |
| `hasError` | `true`: status `error`, or an error message |
| `from`, `to` | the start time in ms: `from <= startedAt < to` |
| `rootOnly` | `true`: spans with no parent |
| `attributes` | exact values at attribute paths |
| `and`, `or`, `not` | filters inside a filter (below) |

Text, kind and time together:

```sh
curl localhost:4318/v1/count -d '{
  "filter": {
    "text": {"words": "refund"},
    "kind": "tool_call",
    "from": 3000
  }
}'
```

```json
{"count": 1}
```

A time range. `to` is not in the range:

```sh
curl localhost:4318/v1/count -d '{"filter": {"from": 2000, "to": 3000}}'
```

```json
{"count": 2}
```

Tag, service and environment:

```sh
curl localhost:4318/v1/count -d '{
  "filter": {
    "tag": "beta",
    "service": "api",
    "environment": "prod"
  }
}'
```

```json
{"count": 1}
```

**Attributes.** A dot is a step in the path. So `user.plan` matches the nested `{"user": {"plan": "pro"}}` and also the flat OpenTelemetry key `"user.plan"`. Resource attributes of OpenTelemetry are under `resource` (for example `resource.host.name`).

```sh
curl localhost:4318/v1/count -d '{
  "filter": {
    "attributes": {"user.plan": "pro", "retries": 2}
  }
}'
```

```json
{"count": 1}
```

### AND, OR, NOT

`and: [filter]`: every one holds. `or: [filter]`: at least one holds. `not: filter`: it does not hold. They sit next to the other fields.

Tool calls, or spans of the model `gpt-y`:

```sh
curl localhost:4318/v1/count -d '{
  "filter": {
    "or": [{"kind": "tool_call"}, {"model": "gpt-y"}]
  }
}'
```

```json
{"count": 3}
```

Spans that do not have the model `gpt-x`. A span with no model counts too: it does not have that value.

```sh
curl localhost:4318/v1/count -d '{"filter": {"not": {"model": "gpt-x"}}}'
```

```json
{"count": 6}
```

Agent runs (of user `u2`, or with the word "refund") that are not named "chat":

```sh
curl localhost:4318/v1/count -d '{
  "filter": {
    "kind": "agent_run",
    "or": [{"userId": "u2"}, {"text": {"words": "refund"}}],
    "not": {"name": "chat"}
  }
}'
```

```json
{"count": 2}
```

Nested: (a tool call or a model call) and not (failed, or of the model `gpt-y`):

```sh
curl localhost:4318/v1/count -d '{
  "filter": {
    "and": [
      {"or": [{"kind": "tool_call"}, {"kind": "model_generation"}]},
      {"not": {"or": [{"hasError": true}, {"model": "gpt-y"}]}}
    ]
  }
}'
```

```json
{"count": 2}
```

A filter can be at most 32 levels deep. Each `and`, `or` and `not` is one level.

## Questions about whole traces

`POST /v1/traces/find` returns traces, each with its totals. `count` is every match, not only the ones on this page.

| field | matches the trace when |
|---|---|
| `anySpan: [filter]` | for each filter in the list, some span of the trace matches it |
| `root: filter` | the root span matches |
| `anyScore: [scoreFilter]` | for each entry, some score of the trace matches |
| `filter: traceFilter` | the trace matches: `traceId`, `userId`, `sessionId`, `name` (of the root), `hasError`, `from`, `to`, `tag`, `service`, `environment`, ranges of totals, and `and`, `or`, `not` |

**Two conditions on two different spans of one trace:** a failed tool call, and a model call of `gpt-x`.

```sh
curl localhost:4318/v1/traces/find -d '{
  "anySpan": [
    {"kind": "tool_call", "hasError": true},
    {"kind": "model_generation", "model": "gpt-x"}
  ]
}'
```

```json
{
  "count": 1,
  "traces": [{"traceId": "t1", "name": "chat", "spanCount": 3, "errorCount": 1}],
  "nextCursor": null
}
```

**The root span.** In `t2` only a child span has "refund", so `t2` is not found:

```sh
curl localhost:4318/v1/traces/find -d '{"root": {"text": {"words": "refund"}}}'
```

```json
{
  "count": 2,
  "traces": [
    {"traceId": "t3", "rootSpanId": "r3"},
    {"traceId": "t1", "rootSpanId": "r1"}
  ],
  "nextCursor": null
}
```

**Ranges of totals.** `spanCount`, `errorCount`, `inputTokens`, `outputTokens`, `totalTokens`, `costNanos` and `durationMs`, each `{"min": a, "max": b}` (both ends are in the range; leave one out for no end). Cost is in nano-dollars: one dollar is `{"costNanos": {"min": 1000000000}}`. Traces that cost more than $0.0001:

```sh
curl localhost:4318/v1/traces/find -d '{"filter": {"costNanos": {"min": 100001}}}'
```

```json
{"count": 1, "traces": [{"traceId": "t1", "costNanos": 1500000}], "nextCursor": null}
```

**OR on traces:** failed, or 1 to 15 tokens in total.

```sh
curl localhost:4318/v1/traces/find -d '{
  "filter": {
    "or": [{"hasError": true}, {"totalTokens": {"min": 1, "max": 15}}]
  }
}'
```

```json
{
  "count": 2,
  "traces": [
    {"traceId": "t2", "errorCount": 0, "inputTokens": 10, "outputTokens": 5},
    {"traceId": "t1", "errorCount": 1, "inputTokens": 100, "outputTokens": 50}
  ],
  "nextCursor": null
}
```

**NOT on traces:** traces with no tool call at all.

```sh
curl localhost:4318/v1/traces/find -d '{"filter": {"not": {"anySpan": [{"kind": "tool_call"}]}}}'
```

```json
{"count": 1, "traces": [{"traceId": "t2", "spanCount": 2}], "nextCursor": null}
```

**Previews.** `previewChars` adds the first characters of the trace's input and output to each row. The input is the root's; the output is of the span that ended last and has one. The trace list is oldest first here (`sort: "oldest"`):

```sh
curl localhost:4318/v1/traces/find -d '{
  "filter": {"userId": "u1"},
  "sort": "oldest",
  "previewChars": 10
}'
```

```json
{
  "count": 2,
  "traces": [
    {"traceId": "t1", "inputPreview": "please ref", "outputPreview": "refund pol"},
    {"traceId": "t3", "inputPreview": "refund", "outputPreview": ""}
  ],
  "nextCursor": null
}
```

**Only the count:** `"limit": 0`.

```sh
curl localhost:4318/v1/traces/find -d '{"limit": 0}'
```

```json
{"count": 3, "traces": [], "nextCursor": null}
```

## Pages and cursors

A list returns `limit` rows (default 50, at most 10,000) and a `nextCursor`. Give it back as `cursor` for the next page. On the last page `nextCursor` is `null`. The first page of two traces:

```sh
curl localhost:4318/v1/traces/find -d '{"limit": 2}'
```

```json
{
  "count": 3,
  "traces": [
    {"traceId": "t3", "startedAt": 3000},
    {"traceId": "t2", "startedAt": 2000}
  ],
  "nextCursor": "eyJsaXN0IjoidHJhY2Vz..."
}
```

The same question with the whole `nextCursor` of that answer gives the next page:

```sh
curl localhost:4318/v1/traces/find -d '{
  "limit": 2,
  "cursor": "PASTE_NEXT_CURSOR_HERE"
}'
```

```json
{"count": 3, "traces": [{"traceId": "t1", "startedAt": 1000}], "nextCursor": null}
```

- A cursor is a place in the sort order, not a saved result. Each page costs about as much as page 1 (there is no offset).
- While writes go on, a row is never returned twice and never skipped, as long as its sort key does not change. A new row that sorts before the cursor is not returned.
- A cursor works only with the same list and the same `sort`. A cursor of `GET /v1/traces/:id/spans` does not hold its trace id: give it only with the same trace.

## Add up numbers

`POST /v1/aggregate`: the count of spans, and exact sums, per group.

- `metrics`: `inputTokens`, `outputTokens`, `totalTokens`, `costNanos`, `durationMs`, `errorCount`, `cacheReadTokens`, `cacheWriteTokens`, `reasoningTokens`, `inputCostNanos`, `outputCostNanos`, `timeToFirstTokenMs`. `sums` come in the order of `metrics`.
- `groupBy`: `"all"` (the default), `{"field": "model"}` (also `traceId`, `kind`, `userId`, `sessionId`, `name`, `tag`), `{"attribute": "user.plan"}`, or `{"time": {"bucketMs": 3600000}}`.
- `filter`: a span filter, as above.

Tokens and cost per model. Cost is in nano-dollars: 1500000 is $0.0015. Spans with no model have the key `null`:

```sh
curl localhost:4318/v1/aggregate -d '{
  "groupBy": {"field": "model"},
  "metrics": ["totalTokens", "costNanos"]
}'
```

```json
{
  "rows": [
    {"key": null, "count": 5, "sums": [0, 0]},
    {"key": "gpt-x", "count": 1, "sums": [150, 1500000]},
    {"key": "gpt-y", "count": 1, "sums": [15, 100000]}
  ]
}
```

With no `groupBy`, all spans are one group:

```sh
curl localhost:4318/v1/aggregate -d '{
  "metrics": ["inputTokens", "outputTokens", "costNanos", "durationMs"]
}'
```

```json
{"rows": [{"key": null, "count": 7, "sums": [110, 55, 1600000, 6300]}]}
```

**Top N.** The user with the highest cost. `sort` by a sum (`{"sum": 0}` is the first metric), by `count`, or by a percentile; `"order": "asc"` turns it around:

```sh
curl localhost:4318/v1/aggregate -d '{
  "groupBy": {"field": "userId"},
  "metrics": ["costNanos"],
  "sort": {"by": {"sum": 0}},
  "limit": 1
}'
```

```json
{"rows": [{"key": "u1", "count": 5, "sums": [1500000]}]}
```

**By an attribute.** The key keeps its type (`"1"`, `1` and `true` are three groups):

```sh
curl localhost:4318/v1/aggregate -d '{
  "groupBy": {"attribute": "user.plan"},
  "metrics": ["durationMs"]
}'
```

```json
{
  "rows": [
    {"key": null, "count": 6, "sums": [6100]},
    {"key": "pro", "count": 1, "sums": [200]}
  ]
}
```

### Time series

`{"time": {"bucketMs": ...}}` groups by time. Buckets start at the Unix epoch, so a bucket of a day is a UTC day. Only buckets with a span come back: a chart fills the others with zero. Root spans per second:

```sh
curl localhost:4318/v1/aggregate -d '{
  "filter": {"rootOnly": true},
  "groupBy": {"time": {"bucketMs": 1000}}
}'
```

```json
{
  "rows": [
    {"key": 1000, "count": 1, "sums": []},
    {"key": 2000, "count": 1, "sums": []},
    {"key": 3000, "count": 1, "sums": []}
  ]
}
```

**A series per value:** add `thenBy` (a field or an attribute). `key` is the bucket and `key2` the value. Cost per model per second:

```sh
curl localhost:4318/v1/aggregate -d '{
  "groupBy": {"time": {"bucketMs": 1000}},
  "thenBy": {"field": "model"},
  "metrics": ["costNanos"]
}'
```

```json
{
  "rows": [
    {"key": 1000, "key2": null, "count": 2, "sums": [0]},
    {"key": 1000, "key2": "gpt-x", "count": 1, "sums": [1500000]},
    {"key": 2000, "key2": null, "count": 1, "sums": [0]},
    {"key": 2000, "key2": "gpt-y", "count": 1, "sums": [100000]},
    {"key": 3000, "key2": null, "count": 2, "sums": [0]}
  ]
}
```

With `thenBy`, `sort` and `limit` choose whole series: `"sort": {"by": {"sum": 0}}, "limit": 10` gives the 10 values with the highest sum over all buckets, each with every bucket.

### Percentiles

`percentiles: [{"p": 95}]` is the 95th percentile of the duration. `of` picks another value (`costNanos`, `totalTokens`, `inputTokens`, `outputTokens`, `timeToFirstTokenMs`, ...). Exact by default (the nearest-rank rule). Spans with no value do not count: a span that has not ended has no duration.

```sh
curl localhost:4318/v1/aggregate -d '{"percentiles": [{"p": 50}, {"p": 95}]}'
```

```json
{"rows": [{"key": null, "count": 7, "percentiles": [500, 4000]}]}
```

`{"p": 95, "approx": true}` uses a sketch: at most 1% off, and small memory for any number of spans.

Percentiles of cost and of tokens, per kind. `null`: no span of the group has a cost.

```sh
curl localhost:4318/v1/aggregate -d '{
  "groupBy": {"field": "kind"},
  "metrics": ["costNanos"],
  "percentiles": [{"p": 50, "of": "costNanos"}, {"p": 100, "of": "totalTokens"}, {"p": 50}]
}'
```

```json
{
  "rows": [
    {"key": "agent_run", "count": 3, "sums": [0], "percentiles": [null, 0, 1000]},
    {"key": "model_generation", "count": 2, "sums": [1600000], "percentiles": [100000, 150, 500]},
    {"key": "tool_call", "count": 2, "sums": [0], "percentiles": [null, 0, 100]}
  ]
}
```

How fast a sum is: a sum with a filter on `kind`, `model` and time only, grouped by kind, model or whole hours, reads saved sums per hour. Every other sum visits each matching span ([limits.md](limits.md#queries)).

## Sessions

A session is a conversation: the traces with one `sessionId`. Newest first, with sums and the first input and last output:

```sh
curl localhost:4318/v1/sessions/find -d '{}'
```

```json
{
  "count": 1,
  "sessions": [
    {
      "sessionId": "s1",
      "userId": "u1",
      "traceCount": 1,
      "errorCount": 1,
      "costNanos": 1500000,
      "firstInput": "please refund my order",
      "lastOutput": "refund policy applies"
    }
  ],
  "nextCursor": null
}
```

The filter of `/v1/sessions/find` takes `userId`, `from` and `to` (the start of the session). One session with its traces, oldest first:

```sh
curl localhost:4318/v1/sessions/s1
```

```json
{
  "session": {"sessionId": "s1", "userId": "u1", "traceCount": 1, "costNanos": 1500000},
  "traces": [{"traceId": "t1", "name": "chat", "spanCount": 3, "errorCount": 1}]
}
```

## Scores (evals and feedback)

A score is a number, a yes/no or a label on a trace, a span or a session. It can come long after the trace: from a person, an LLM judge or a test.

Write one:

```sh
curl localhost:4318/v1/scores \
  -H 'content-type: application/json' \
  -d '{
    "scores": [
      {"traceId": "t3", "name": "quality", "value": 0.9, "source": "llm-judge"}
    ]
  }'
```

```json
{"written": 1}
```

The time of the score is the time the server gets it. For another time, give `at` in ms since 1970. The score can be read after the next commit.

The scores of a trace, by time:

```sh
curl localhost:4318/v1/traces/t1/scores
```

```json
{
  "scores": [
    {"spanId": "m1", "name": "hallucination", "value": 1.0, "at": 2},
    {"spanId": null, "name": "quality", "value": 0.4, "at": 3}
  ]
}
```

Traces by their scores (`anyScore` takes `name`, `min`, `max`, `label`, `source`):

```sh
curl localhost:4318/v1/traces/find -d '{
  "anyScore": [{"name": "quality", "label": "fail", "source": "human"}]
}'
```

```json
{"count": 1, "traces": [{"traceId": "t2", "userId": "u2"}], "nextCursor": null}
```

**Sums of scores.** The average and the count per label of the scores with one name, per group. Per model of the trace:

```sh
curl localhost:4318/v1/scores/aggregate -d '{
  "score": {"name": "tone"},
  "groupBy": {"traceField": "model"}
}'
```

```json
{
  "rows": [
    {"key": null, "count": 2, "labels": {"polite": 1, "rude": 1}},
    {"key": "gpt-y", "count": 1, "labels": {"polite": 1}}
  ]
}
```

The average of a yes/no score is the share of yes (here 3 of 5):

```sh
curl localhost:4318/v1/scores/aggregate -d '{"score": {"name": "helpful"}}'
```

```json
{"rows": [{"key": null, "count": 5, "avg": 0.6}]}
```

The average per day (of the score's own time):

```sh
curl localhost:4318/v1/scores/aggregate -d '{
  "score": {"name": "depth"},
  "groupBy": {"time": {"bucketMs": 86400000}}
}'
```

```json
{
  "rows": [
    {"key": 0, "count": 1, "avg": 0.5},
    {"key": 86400000, "count": 2, "avg": 0.5}
  ]
}
```

To compare two experiments, run the same query twice with a `traces` filter, for example `"traces": {"root": {"attributes": {"experiment": "A"}}}` and then `"B"`. All fields: [`crates/server/docs/reference.md`, "Query API"](../../crates/server/docs/reference.md#query-api) (the item "Scores for evals").

## Read one trace

Every span with its text:

```sh
curl localhost:4318/v1/traces/t2
```

```json
{
  "spans": [
    {
      "spanId": "r2",
      "parentSpanId": null,
      "kind": "agent_run",
      "input": "hello world"
    },
    {
      "spanId": "m2",
      "parentSpanId": "r2",
      "kind": "model_generation",
      "input": "policy refund"
    }
  ]
}
```

A trace with very many spans (an agent that ran for hours) can be hundreds of MB. Read its tree in pages without the text, then the text of one span:

```sh
curl 'localhost:4318/v1/traces/t1/spans?limit=2'
```

```json
{
  "count": 3,
  "spans": [
    {"spanId": "r1", "parentSpanId": null, "kind": "agent_run", "startedAt": 1000},
    {"spanId": "m1", "parentSpanId": "r1", "kind": "model_generation", "startedAt": 1100}
  ],
  "nextCursor": "eyJsaXN0IjoidHJhY2Ug..."
}
```

```sh
curl localhost:4318/v1/traces/t1/spans/m1
```

```json
{
  "traceId": "t1",
  "spanId": "m1",
  "kind": "model_generation",
  "model": "gpt-x",
  "inputTokens": 100,
  "outputTokens": 50,
  "cost": 0.0015,
  "input": "what is the refund policy",
  "output": "the refund policy is thirty days"
}
```

## Export

`POST /v1/export` sends every span that matches a span filter, one JSON object per line, oldest first. The lines have the shape that a write takes, so they load back into a store (`magpie-server import --format magpie`). It streams: the server holds only a few MB, for a store of any size.

Every span of the store, to a file:

```sh
curl localhost:4318/v1/export -d '{}' -o spans.ndjson
```

With a filter, only those spans:

```sh
curl localhost:4318/v1/export -d '{"filter": {"traceId": "t2"}}' -o t2.ndjson
```

`t2.ndjson`:

```json
{"traceId": "t2", "spanId": "r2", "kind": "agent_run", "input": "hello world"}
{"traceId": "t2", "spanId": "m2", "kind": "model_generation", "input": "policy refund"}
```

`POST /v1/export/scores` does the same for scores (`{"from": a, "to": b}` on the time of the score).

## When a query is wrong

A query with an unknown field, or a value of the wrong type, gets `400`. It is never read as "match everything".

The message gives the place and what was expected. It never quotes the request, because a prompt can be private: the server cuts the value out and gives a short hash and a length. The answer to this query has status `400`:

```sh
curl localhost:4318/v1/count -d '{"filter": {"text": {"word": "refund"}}}'
```

```json
{"error": "bad request body: an unknown name, expected one of `words`, `phrase`, `contains`, `prefix` at line 1 column 27 (detail sha256=d9e0c4f036f1b555, 99 bytes). For example: {\"q\": \"refund is:error\", \"from\": \"24h\"}"}
```

Use `words` in place of `word`. Since 0.2.0, this error includes a sample query. The library (Rust, Node, Python) gives the full message, with the value: there the caller has the data.

<!-- check: stop -->

## Trace contracts

`POST /v1/contracts/check` checks a JSON rule on the traces as they are now. The answer is `PASS`, `FAIL` or `UNKNOWN`. Scope picks the traces. A missing value is `UNKNOWN`, not a pass.

```sh
curl localhost:4318/v1/contracts/check -d '{
  "version": 1,
  "scope": {},
  "mode": "forbid",
  "predicate": {"steps": [{"span": {"kind": "tool_call", "hasError": true}}]}
}'
```

On the sample data the verdict is `FAIL`: `t1` has the failed tool span `tl1`. `POST /v1/contracts/verify` checks the same rule against traces whose verdict is already known. The command line is `magpie-server contract check` and `magpie-server contract verify`. The full rules are on the docs page of contracts.

## The same queries in the library

The Node and Python packages take the same JSON as the server.

| server | Node | Python |
|---|---|---|
| `POST /v1/search` | `store.search(q)` (rows), `store.searchPage(q)` (with `nextCursor`) | `store.search(q)`, `store.search_page(q)` |
| `POST /v1/count` | `store.count(filter)` | `store.count(filter)` |
| `POST /v1/traces/find` | `store.findTraces(q)` | `store.find_traces(q)` |
| `POST /v1/aggregate` | `store.aggregate(q)` (the rows) | `store.aggregate(q)` |
| `GET /v1/traces/:id` | `store.getTrace(id)` (the spans) | `store.get_trace(id)` |
| `GET /v1/traces/:id/spans` | `store.traceSpans({traceId, limit, cursor})` | `store.trace_spans({...})` |
| `GET /v1/traces/:id/spans/:spanId` | `store.getSpan({traceId, spanId})` | `store.get_span({...})` |
| `POST /v1/traces/diff` | `store.diffTraces(q)` | `store.diff_traces(q)` |
| `POST /v1/traces/why` | `store.whyTraces(q)` | `store.why_traces(q)` |
| `POST /v1/contracts/check` | `store.checkContract(c)` | `store.check_contract(c)` |
| `POST /v1/contracts/verify` | `store.verifyContract(q)` | `store.verify_contract(q)` |
| `POST /v1/sessions/find`, `GET /v1/sessions/:id` | `store.findSessions(q)`, `store.getSession(id)` | `store.find_sessions(q)`, `store.get_session(id)` |
| `POST /v1/scores` | `store.writeScores(scores)` | `store.write_scores(scores)` |
| `GET /v1/traces/:id/scores` | `store.getScores(id)` | `store.get_scores(id)` |
| `POST /v1/scores/aggregate` | `store.aggregateScores(q)` | `store.aggregate_scores(q)` |
| `POST /v1/export` | `store.export({filter})` | `store.export({"filter": ...})` |

In Python, `true` is `True` and `null` is `None`. In Rust, the same queries are typed structs (`Filter`, `TraceQuery`, `AggregateQuery`, ...) with the same field names in snake_case; their JSON shape is the one above. The full API of each package: [Node.js](https://docs.magpiedb.com/libraries/node), [Python](https://docs.magpiedb.com/libraries/python).
