# magpiedb (Python)

The Python package of Magpie (the Rust crate `magpiedb`): a trace store for AI agents in one folder. Full-text search over span input and output, whole-trace queries, and sums. Built with pyo3 and maturin. One wheel (abi3) for CPython 3.9 and newer.

Not on PyPI yet. It will be `pip install magpiedb`, and the import name is `magpiedb` too (the name `magpie` is taken on PyPI by another project).

## Example

```python
import time
from magpiedb import Store

now = int(time.time() * 1000)  # times are Unix milliseconds
with Store.open("./traces") as store:
    store.write([
        {"traceId": "t1", "spanId": "s1", "kind": "agent_run", "startedAt": now, "input": "please refund my order"},
        {"traceId": "t1", "spanId": "s2", "parentSpanId": "s1", "kind": "tool_call", "startedAt": now, "error": "timeout"},
    ])
    store.commit()
    print(store.search({"filter": {"text": {"words": "refund"}}, "limit": 10}))
    print(store.find_traces({"anySpan": [{"kind": "tool_call", "hasError": True}], "limit": 10}))
```

## Install from source

Needs Rust (stable) and `uv` (or any Python 3.9+ with a venv).

```sh
cd bindings/python
uv venv .venv && uv pip install --python .venv/bin/python "maturin>=1.9.4,<2"
.venv/bin/maturin develop --release --uv          # builds the module and installs it into .venv
.venv/bin/python -m unittest discover -s tests    # tests/test_store.py and the shared examples (tests/test_examples.py)
.venv/bin/python ../../bench/python/run.py dev    # the 8 benchmark checks; first run `node bench/gen.mjs dev` in the repo root
.venv/bin/maturin build --release -o dist         # a wheel for this machine: dist/magpiedb-0.1.0-cp39-abi3-<platform>.whl
```

## API

Every call blocks until the engine is done, and releases the GIL while the engine works: other Python threads run, and calls from many threads run at the same time. For asyncio, use `await asyncio.to_thread(store.search, query)`. Types for every call and every key are in `python/magpie/__init__.pyi`.

| call | returns | benchmark query (bench/SPEC.md) |
|---|---|---|
| `Store.open(path, **options)` (same as `Store(path, **options)`) | `Store` | |
| `write(spans)` | count written. Does not look for an older version. | |
| `upsert(spans)` | count. Replaces the span with the same `traceId` + `spanId`. | |
| `write_scores(scores)` | count. Replaces the score with the same trace, span, name, source. | |
| `delete_trace(trace_id)` | `None` | |
| `drop_before(cutoff_ms)` | `{cutoff, spansDropped, tracesDropped, tracesCut, segmentsRemoved}`. Retention: removes every span that started before the cutoff, and commits. See below. | |
| `delete_traces(what)` | `{tracesDeleted, spansDeleted, scoresDeleted, segmentsTouched, segmentsWithDeleted}`. Deletes whole traces for privacy, and commits. `what` is `{"userId"}`, `{"sessionId"}`, `{"traceIds"}` or `{"filter"}`. See below. | |
| `delete_user(user_id)`, `delete_session(session_id)` | the same answer: `delete_traces({"userId": ...})`, `delete_traces({"sessionId": ...})` | |
| `purge_deleted()` | `{segmentsRewritten, docsRewritten, docsRemoved, segmentsWithDeleted, bytesBefore, bytesAfter}`. Takes the bytes of deleted data off the disk. See below. | |
| `commit()` | operation stamp. Writes become searchable. | |
| `search({"filter", "sort", "limit", "cursor", "previewChars"})` | `[{traceId, spanId, startedAt}]` | Q2 |
| `search_page({"filter", "sort", "limit", "cursor", "previewChars"})` | `{spans, nextCursor}` | |
| `count(filter=None)` | number of spans | Q1, Q3, Q8 |
| `get_trace(trace_id)` | every span, every key | Q4 |
| `get_scores(trace_id)` | every score of the trace | |
| `trace_spans({"traceId", "limit", "cursor"})` | `{count, spans: [lightSpan], nextCursor}`: the spans of a trace without their text, oldest first | |
| `get_span({"traceId", "spanId"})` | one span with every key, or `None` | |
| `export({"filter"})` | an iterator of `str`: JSON Lines, one span per line, oldest first | |
| `export_scores({"from", "to"})` | an iterator of `str`: JSON Lines, one score per line | |
| `find_traces({"filter", "root", "anySpan", "anyScore", "sort", "limit", "cursor", "previewChars"})` | `{count, traces: [summary], nextCursor}` | Q5, Q7, Q17 |
| `aggregate({"filter", "groupBy", "thenBy", "metrics", "percentiles", "sort", "limit"})` | `[{key, key2, count, sums, percentiles}]` | Q6, Q14, Q18, Q19, Q21 |
| `find_sessions({"filter", "sort", "limit"})` | `{count, sessions: [session]}`, newest first | Q13 |
| `get_session(session_id)` | `{session, traces: [summary]}` (traces oldest first), or `None` | |
| `span_count()`, `trace_count()`, `segment_count()`, `disk_bytes()` | int | |
| `refresh()` | Read-only stores: pick up new commits now (they also do it on their own). | |
| `close()` | Commits, waits for merges, frees the folder for another writer. A `with` block calls it. | |

Method names are snake_case. The dicts (spans, scores, queries, answers) have the camelCase keys of the `magpiedb` JSON shape (`traceId`, `startedAt`, `inputTokens`, `anySpan`, `hasError`): the same as in the Node package and in the `magpie-server` query API. `testdata/query-examples.json` has examples with their answers, and the Node, server and Python tests all run them. Shapes that are not plain values:

- text: `{"words": "refund policy"}` (every word, in any order) or `{"phrase": "refund policy"}` (the words in this order). In `words`, a space makes two words free of each other; characters with no space between them are found together, in their order: `e-mail`, `user@example.com`, an id with dashes, a run of Thai or Chinese characters
- text inside a word: `{"contains": "fund pol"}` is the string as you type it for `LIKE '%...%'`. One piece is found anywhere in a word: `und` finds `refund`, `funding`, `REFUNDED`. With a space or a sign in it, the first piece is the end of a word, the last piece is the start of a word, the pieces between are whole words, and all are next to each other: `fund pol` finds `refund policy`. `{"prefix": "refund pol"}`: whole words, and the last one may go on (`refund` finds `refunded`). One character of Thai or Korean finds the runs that have it. It is not a byte-for-byte `LIKE`: signs and spaces are not in the index, so `a-b`, `a b` and `a,b` are the same; a word of 256 bytes or more and the `error` text are not searched. The cost follows the number of different words in the store, not the amount of text: a piece of one or two letters matches most words and is slow. A text of several pieces whose pieces match more than 16,384 different words in one segment fails with an error that says so: make the first or the last piece longer
- sort: `"newest"` (default) or `"oldest"`
- groupBy: `"all"`, `{"field": "model"}` (also `traceId`, `kind`, `userId`, `sessionId`, `name`, `tag`), `{"attribute": "user.plan"}`, `{"time": {"bucketMs": 3600000}}`. Time buckets start at the Unix epoch (a bucket of a day is a UTC day), and only buckets with a span are returned
- group by `tag`: a span with two tags is in both groups, so the counts of the groups add up to more than the spans. A tag given twice on one span counts once
- group by `attribute`: the path is read as in the attributes filter. The key keeps its type: `"1"`, `1` and `True` are three groups (`1.0` is `1`). A span with a list at the path is in the group of each value. A span with no value there (no such path, `None`, a dict) has the key `None`. Attributes have no column: every value of the path is read in each part of the store, so a path with very many values is slow
- thenBy: a second key, for a time series per value: `{"groupBy": {"time": {"bucketMs": 3600000}}, "thenBy": {"field": "model"}, "metrics": ["costNanos"]}` is the cost per model per hour, one row per hour and model (`key` is the hour, `key2` the model). `groupBy` must be a time bucket; `thenBy` is a field or an attribute. Rows come by bucket (oldest first)
- metrics (exact sums): `"inputTokens"`, `"outputTokens"`, `"totalTokens"`, `"costNanos"`, `"durationMs"`, `"errorCount"` (failed spans)
- percentiles: `[{"p": 95}, {"p": 99.9, "approx": True}, {"p": 95, "of": "costNanos"}]`. `of`: `"durationMs"` (default), `"costNanos"`, `"totalTokens"`, `"inputTokens"`, `"outputTokens"`. Exact by the nearest-rank rule; `approx` is a sketch, at most 1% off. Spans with no value do not count (for the duration: spans that have not ended; for the cost: spans with no cost); a group where none has a value gets `None`. `percentiles` is in the row only when the query asks for some
- aggregate sort: `{"by": "count"}`, `{"by": {"sum": 0}}` (the row's `sums[0]`), `{"by": {"percentile": 0}}`; `order` `"desc"` (default) or `"asc"`. Ties by key; `None` values last. With `limit`: top-N, e.g. the 10 users with the highest cost
- sort and limit with `thenBy` are about the series, not single rows. A series is one value of `thenBy` over all buckets. The series are put in order by their count, sum or percentile over all matching spans, the first `limit` series are kept, and every bucket of a kept series is returned. `{"groupBy": {"time": {"bucketMs": 86400000}}, "thenBy": {"field": "userId"}, "metrics": ["costNanos"], "sort": {"by": {"sum": 0}}, "limit": 10}` is the 10 users with the highest cost in the whole time range, each with all its days
- attributes filter: `[("user.plan", "pro")]` (pairs of path and value) or `{"user.plan": "pro"}`
- filter trees: a span filter and a trace filter can hold filters of their own shape in `"and": [filter]` (every one holds), `"or": [filter]` (at least one holds; an empty list matches nothing) and `"not": filter` (it does not hold). They are conditions like the other keys: `{"kind": "tool_call", "or": [{"name": "a"}, {"name": "b"}], "not": {"hasError": True}}` is a tool call named a or b that did not fail. A span with no value for a key does not have that value: `{"not": {"model": "x"}}` also matches the spans with no model. There is no query language as text: a saved view or an alert keeps this JSON
- trace filter: `traceId`, `userId`, `sessionId`, `name` (of the root span), `hasError`, `from`, `to`, `tag`, `service`, `environment`; a range `{"min", "max"}` of each total of the trace: `spanCount`, `errorCount`, `inputTokens`, `outputTokens`, `totalTokens`, `costNanos`, `durationMs` (both ends are included and each may be left out; one dollar is `{"min": 10**9}`; the duration is the end of the latest span minus the start of the earliest, and a trace with no ended span has none, so it is in no duration range); `"root": filter` (the root span, `rootSpanId`, meets it); `"anySpan": [filter]` (for each entry, some span meets it); `"anyScore": [scoreFilter]`; and `and`, `or`, `not`. `find_traces` also takes `root`, `anySpan` and `anyScore` next to `filter`, with the same meaning. Traces that failed or cost a dollar and have no tool call: `{"filter": {"or": [{"hasError": True}, {"costNanos": {"min": 10**9}}], "not": {"anySpan": [{"kind": "tool_call"}]}}}`. `rootOnly` in `anySpan` asks for some span with no parent; `root` asks for the one root of the trace
- sessions: a trace's session is the `sessionId` of its root span, or else of its earliest span that has one. A session row has `traceCount`, `spanCount`, `errorCount`, tokens and `costNanos` (sums over its traces), `startedAt` (its first trace's start), `endedAt`, `userId` (of its earliest trace that has one), `firstTraceId` and `firstInput` (the first 200 characters of that trace's input), `lastTraceId` and `lastOutput` (the same of the latest trace's output; both by the rule of trace previews). First trace: earliest start, ties by `traceId`; last trace: latest start, ties by `traceId` ascending. Session filter: `userId`, `from`, `to` (the session start). `find_sessions` pages by `cursor` as the other lists; `get_session` returns every trace of the session (for a very large one, page `find_traces` with `filter.sessionId`)
- very large traces: `get_trace` returns every span with its text; for a trace of 100,000 spans that is hundreds of MB. `trace_spans` returns pages of rows with `spanId`, `parentSpanId`, `name`, `kind`, `model`, `startedAt`, `endedAt`, `hasError`, `inputTokens`, `outputTokens`, `cost` (the names and values of the span's keys; no text), in the order of `get_trace` (`startedAt`, then `spanId`), with the `count` of all spans of the trace. `get_span` gets the text of one step. Each page reads the time of every span of the trace once, so for a whole trace use a large `limit`. All keys come from columns but `parentSpanId`, which is read from the stored span of each row of the page that has a parent
- export: `for chunk in store.export({"filter": f})` gives every span that matches (no argument: every span; a time range is `{"filter": {"from": a, "to": b}}`), oldest first. Each `chunk` is a `str` of whole lines, each ended by `"\n"`, at most a few MB; the next chunk is made when the loop asks for it, so memory stays small for a store of any size. A line is one span as JSON, in the shape that `write` takes: `store2.write([json.loads(line) for line in chunk.splitlines()])` loads it back. A line has no line break inside, also not U+2028, U+2029 or U+0085 (they are written as escapes), so `str.splitlines` is safe. To a file: `f.write(chunk)` for each chunk. The export reads the commit of the moment of the call (later writes and deletes are not in it) and keeps that commit's files open until the loop ends; `break` or `.close()` on the iterator gives it up. A bad query raises at the call. `export_scores` does the same for scores (a time range on `at`; in no promised order; the shape that `write_scores` takes)
- `limit` (search, find_traces, find_sessions, trace_spans): default 50. `limit` (aggregate): default every row. `groupBy`: default `"all"`
- pages: give the `nextCursor` of a page as `cursor` to get the next one; `nextCursor` is `None` on the last page. Ties: `spanId`, then `traceId` (spans); `traceId` (traces); `sessionId` (sessions). A cursor is a position in the sort order (the key of the last row), not a saved result: each page is read as of its own call, and costs about as much as page 1 (no offset). A row whose sort key does not change is returned exactly once, in order, also while writes go on; a new row that sorts before the position (with `"newest"`: newer than page 1) is not returned and does not shift later pages; a new row that sorts after it comes on a later page. A trace whose start moves during the walk (an earlier span arrives) can come twice or not at all. A cursor given with another `sort`, or to another list, is an error, and so is a string that is not a cursor.
- previews: with `previewChars`, every row has `inputPreview` and `outputPreview`: the first `previewChars` characters of each span's `input` and `output` (search); of the root span's `input` and `output` (traces); a root with no input gives the input of the earliest span that has one (start, then span id), a root with no output gives the output of the span that ended last among those that have one (ties: earlier start, then smaller span id). Read from the stored spans: one stored span per search row; one per trace when its root has both texts. Without it, the rows have no such keys
- group key: the value, the bucket start, or `None` (groupBy `"all"`, or spans with no value). For an attribute the value can also be an int, a float or a bool. Rows by key: `None`, then text, then `True` and `False`, then numbers. `key2` is in the row only with `thenBy`

Options are keyword arguments of `Store.open`, in snake_case:

| option | values | default |
|---|---|---|
| `durability` | `"none"` (no write log), `"os"` (survives a crash of the process), `"disk"` (survives a crash of the machine) | `"disk"` |
| `commit_interval` | milliseconds from the first uncommitted write to an automatic commit. `None`: no timer. | 500 |
| `compression` | `"lz4"` or `{"zstd": level}` (1 to 22). Chosen when the store is created. | `{"zstd": 3}` |
| `read_only` | open without a writer. Many read-only processes can open one store. | `False` |
| `retention_ms` | keep spans this many milliseconds: the store calls `drop_before(now - retention_ms)` itself, when it opens and then every 10 minutes. | not set: keep everything |
| `max_queued_bytes`, `writer_heap_bytes`, `indexing_threads`, `cluster_by_trace`, `final_segment_bytes`, `trace_cache_spans` | the `magpiedb` options of the same name | the `magpiedb` defaults |

## Rules and limits

- A key the package does not know is an error, not ignored: a typo like `inputToken` must not lose data or widen a filter. The error names the key: ``span 0: unknown field `inputToken` ``. `None` means "not set".
- Errors from the engine are `magpie.MagpieError` (a subclass of `Exception`), with the engine's message. That includes bad input: the engine finds it when it reads the call. A value that JSON cannot hold is Python's own error, raised before the engine sees the call: `ValueError` for NaN and infinity, `TypeError` for an object such as a `datetime` (send times as int milliseconds).
- Times are Unix milliseconds (int). Integers are exact at every size the engine stores (u64 for tokens and sums, i64 for times): Python ints have no limit, so sums above 2^53 stay exact. Larger numbers are an error.
- One writer per folder. Other processes can open it with `read_only=True`.
- Retention: `drop_before(cutoff_ms)` removes every span with `startedAt` before the cutoff. The cutoff is rounded DOWN to a whole hour (the answer's `cutoff` is the time used), so the sums per hour stay exact. A trace with no span left goes with its summary and its scores (`tracesDropped`). A trace with spans on both sides keeps the later ones, and its summary is made again from them, so its start, its root and its sums can change (`tracesCut`). Session rows and sums are exact after it. The call commits what was written before it, then the drop, and returns when the drop is durable. Old data goes as whole files (`segmentsRemoved`); the one file that crosses the cutoff keeps its old spans on disk, not in any answer, until all of it is old (if that is more than 7 days away, the file is written again without them when a third of it is old). With `retention_ms` a span is gone at most 1 hour and 10 minutes after it got too old, plus the time of the drop, while the store is open. A store that is not open drops nothing.
- Deletes for privacy: `delete_traces(what)` removes whole traces: every span, the summary and the scores. `{"userId": ...}` is every trace that has a span of that user (a trace with spans of two users goes whole); `{"sessionId": ...}` is every trace that has a span of that session; `{"traceIds": [...]}` is those traces (their scores also when a trace has no span); `{"filter": {...}}` is every trace that `find_traces` gives for that filter (a filter with no condition is an error). The call commits what was written before it, then the delete, and returns when the delete is durable: from then on no list, count, sum, session, `get_trace`, `get_scores` or text search gives the data. A crash leaves the store before the delete or after it, never between. A span that is written after the call stays, also of the same user: to keep a user out, refuse their spans before they reach the store. The bytes: a deleted span is hidden at once, but its text stays in its file until that file is written again (`segmentsWithDeleted` in the answer counts those files). `purge_deleted()` writes those files again now and waits for it; with `segmentsWithDeleted: 0` in its answer, no file of the store holds data that was deleted before the call (the write log too: the call commits first). It costs the live spans of those files (`docsRewritten`): for a user with traces at all times, that is the whole store. So delete all users of one request first, then purge once. Copies outside the store folder (backups, S3) are not touched.
- Use a `with` block or call `close()`. It commits what is left and frees the folder.
- Each call sends its argument as JSON text to the engine and gets the answer back as JSON text (`json` from the standard library). No asyncio API, and no wheel for the free-threaded Python build (abi3 does not support it).
