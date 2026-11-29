# magpiedb

The Node.js package of Magpie (the Rust crate `magpiedb`): a trace store for AI agents in one folder. Full-text search over span input and output, whole-trace queries, and sums. Built with napi-rs.

Not on npm yet (ANU-23). It will be `npm install magpiedb`, with one `magpiedb-<platform>` package per prebuilt binary.

## Example

```js
import { Store } from 'magpiedb'

const store = await Store.open('./traces')
await store.write([
  { traceId: 't1', spanId: 's1', kind: 'agent_run', startedAt: Date.now(), input: 'please refund my order' },
  { traceId: 't1', spanId: 's2', parentSpanId: 's1', kind: 'tool_call', startedAt: Date.now(), error: 'timeout' },
])
await store.commit()
console.log(await store.search({ filter: { text: { words: 'refund' } }, limit: 10 }))
console.log(await store.findTraces({ anySpan: [{ kind: 'tool_call', hasError: true }], limit: 10 }))
await store.close()
```

## API

Every call returns a Promise. The work runs on a worker thread, not on the JavaScript thread. Types for every call and every field are in `index.d.ts`.

| call | returns | benchmark query (bench/SPEC.md) |
|---|---|---|
| `Store.open(path, options?)` | `Store` | |
| `write(spans)` | count written. Does not look for an older version. | |
| `upsert(spans)` | count. Replaces the span with the same `traceId` + `spanId`. | |
| `writeScores(scores)` | count. Replaces the score with the same trace, span, name, source. | |
| `deleteTrace(traceId)` | | |
| `dropBefore(cutoffMs)` | `{ cutoff, spansDropped, tracesDropped, tracesCut, segmentsRemoved }`. Retention: removes every span that started before the cutoff, and commits. See below. | |
| `deleteTraces(what)` | `{ tracesDeleted, spansDeleted, scoresDeleted, segmentsTouched, segmentsWithDeleted }`. Deletes whole traces for privacy, and commits. `what` is `{ userId }`, `{ sessionId }`, `{ traceIds }` or `{ filter }`. See below. | |
| `deleteUser(userId)`, `deleteSession(sessionId)` | the same answer: `deleteTraces({ userId })`, `deleteTraces({ sessionId })` | |
| `purgeDeleted()` | `{ segmentsRewritten, docsRewritten, docsRemoved, segmentsWithDeleted, bytesBefore, bytesAfter }`. Takes the bytes of deleted data off the disk. See below. | |
| `commit()` | operation stamp. Writes become searchable. | |
| `search({ filter, sort, limit, cursor, previewChars })` | `[{ traceId, spanId, startedAt }]` | Q2 |
| `searchPage({ filter, sort, limit, cursor, previewChars })` | `{ spans, nextCursor }` | |
| `count(filter)` | number of spans | Q1, Q3, Q8 |
| `getTrace(traceId)` | every span, every field | Q4 |
| `getScores(traceId)` | every score of the trace | |
| `traceSpans({ traceId, limit, cursor })` | `{ count, spans: [lightSpan], nextCursor }`: the spans of a trace without their text, oldest first | |
| `getSpan({ traceId, spanId })` | one span with every field, or `null` | |
| `export({ filter })` | an async iterator of strings: JSON Lines, one span per line, oldest first | |
| `exportScores({ from, to })` | an async iterator of strings: JSON Lines, one score per line | |
| `findTraces({ filter, root, anySpan, anyScore, sort, limit, cursor, previewChars })` | `{ count, traces: [summary], nextCursor }` | Q5, Q7, Q17 |
| `aggregate({ filter, groupBy, thenBy, metrics, percentiles, sort, limit })` | `[{ key, key2, count, sums, percentiles }]` | Q6, Q14, Q18, Q19, Q21 |
| `findSessions({ filter, sort, limit })` | `{ count, sessions: [session] }`, newest first | Q13 |
| `getSession(sessionId)` | `{ session, traces: [summary] }` (traces oldest first), or `null` | |
| `spanCount()`, `traceCount()`, `segmentCount()`, `diskBytes()` | number | |
| `refresh()` | Read-only stores: pick up new commits now (they also do it on their own). | |
| `close()` | Commits, waits for merges, frees the folder for another writer. | |

Names are the camelCase names of the `magpiedb` fields (`traceId`, `startedAt`, `inputTokens`, `anySpan`, `hasError`). The shapes are the `magpiedb` JSON shapes, the same as in the `magpie-server` query API; `testdata/query-examples.json` has examples with their answers, and both test suites run them. Shapes that are not plain values:

- text: `{ words: 'refund policy' }` (every word, in any order) or `{ phrase: 'refund policy' }` (the words in this order). In `words`, a space makes two words free of each other; characters with no space between them are found together, in their order: `e-mail`, `user@example.com`, an id with dashes, a run of Thai or Chinese characters
- text inside a word: `{ contains: 'fund pol' }` is the string as you type it for `LIKE '%...%'`. One piece is found anywhere in a word: `und` finds `refund`, `funding`, `REFUNDED`. With a space or a sign in it, the first piece is the end of a word, the last piece is the start of a word, the pieces between are whole words, and all are next to each other: `fund pol` finds `refund policy`. `{ prefix: 'refund pol' }`: whole words, and the last one may go on (`refund` finds `refunded`). One character of Thai or Korean finds the runs that have it. It is not a byte-for-byte `LIKE`: signs and spaces are not in the index, so `a-b`, `a b` and `a,b` are the same; a word of 256 bytes or more and the `error` text are not searched. The cost follows the number of different words in the store, not the amount of text: a piece of one or two letters matches most words and is slow. A text of several pieces whose pieces match more than 16,384 different words in one segment fails with an error that says so: make the first or the last piece longer
- sort: `'newest'` (default) or `'oldest'`
- groupBy: `'all'`, `{ field: 'model' }` (also `traceId`, `kind`, `userId`, `sessionId`, `name`, `tag`), `{ attribute: 'user.plan' }`, `{ time: { bucketMs: 3600000 } }`. Time buckets start at the Unix epoch (a bucket of a day is a UTC day), and only buckets with a span are returned
- group by `tag`: a span with two tags is in both groups, so the counts of the groups add up to more than the spans. A tag given twice on one span counts once
- group by `attribute`: the path is read as in the attributes filter. The key keeps its type: `'1'`, `1` and `true` are three groups (`1.0` is `1`). A span with a list at the path is in the group of each value. A span with no value there (no such path, `null`, an object) has the key `null`. Attributes have no column: every value of the path is read in each part of the store, so a path with very many values is slow
- thenBy: a second key, for a time series per value: `{ groupBy: { time: { bucketMs: 3600000 } }, thenBy: { field: 'model' }, metrics: ['costNanos'] }` is the cost per model per hour, one row per hour and model (`key` is the hour, `key2` the model). `groupBy` must be a time bucket; `thenBy` is a field or an attribute. Rows come by bucket (oldest first)
- metrics (exact sums): `'inputTokens'`, `'outputTokens'`, `'totalTokens'`, `'costNanos'`, `'durationMs'`, `'errorCount'` (failed spans)
- percentiles: `[{ p: 95 }, { p: 99.9, approx: true }, { p: 95, of: 'costNanos' }]`. `of`: `'durationMs'` (default), `'costNanos'`, `'totalTokens'`, `'inputTokens'`, `'outputTokens'`. Exact by the nearest-rank rule; `approx` is a sketch, at most 1% off. Spans with no value do not count (for the duration: spans that have not ended; for the cost: spans with no cost); a group where none has a value gets `null`. `percentiles` is in the row only when the query asks for some
- aggregate sort: `{ by: 'count' }`, `{ by: { sum: 0 } }` (the row's `sums[0]`), `{ by: { percentile: 0 } }`; `order` `'desc'` (default) or `'asc'`. Ties by key; `null` values last. With `limit`: top-N, e.g. the 10 users with the highest cost
- sort and limit with `thenBy` are about the series, not single rows. A series is one value of `thenBy` over all buckets. The series are put in order by their count, sum or percentile over all matching spans, the first `limit` series are kept, and every bucket of a kept series is returned. `{ groupBy: { time: { bucketMs: 86400000 } }, thenBy: { field: 'userId' }, metrics: ['costNanos'], sort: { by: { sum: 0 } }, limit: 10 }` is the 10 users with the highest cost in the whole time range, each with all its days
- attributes filter: `[['user.plan', 'pro']]` (pairs of path and value) or `{ 'user.plan': 'pro' }`
- filter trees: a span filter and a trace filter can hold filters of their own shape in `and: [filter]` (every one holds), `or: [filter]` (at least one holds; an empty list matches nothing) and `not: filter` (it does not hold). They are conditions like the other fields: `{ kind: 'tool_call', or: [{ name: 'a' }, { name: 'b' }], not: { hasError: true } }` is a tool call named a or b that did not fail. A span with no value for a field does not have that value: `{ not: { model: 'x' } }` also matches the spans with no model. There is no query language as text: a saved view or an alert keeps this JSON
- trace filter: `traceId`, `userId`, `sessionId`, `name` (of the root span), `hasError`, `from`, `to`, `tag`, `service`, `environment`; a range `{ min, max }` of each total of the trace: `spanCount`, `errorCount`, `inputTokens`, `outputTokens`, `totalTokens`, `costNanos`, `durationMs` (both ends are included and each may be left out; one dollar is `{ min: 1e9 }`; the duration is the end of the latest span minus the start of the earliest, and a trace with no ended span has none, so it is in no duration range); `root: filter` (the root span, `rootSpanId`, meets it); `anySpan: [filter]` (for each entry, some span meets it); `anyScore: [scoreFilter]`; and `and`, `or`, `not`. `findTraces` also takes `root`, `anySpan` and `anyScore` next to `filter`, with the same meaning. Traces that failed or cost a dollar and have no tool call: `{ filter: { or: [{ hasError: true }, { costNanos: { min: 1e9 } }], not: { anySpan: [{ kind: 'tool_call' }] } } }`. `rootOnly` in `anySpan` asks for some span with no parent; `root` asks for the one root of the trace
- sessions: a trace's session is the `sessionId` of its root span, or else of its earliest span that has one. A session row has `traceCount`, `spanCount`, `errorCount`, tokens and `costNanos` (sums over its traces), `startedAt` (its first trace's start), `endedAt`, `userId` (of its earliest trace that has one), `firstTraceId` and `firstInput` (the first 200 characters of that trace's input), `lastTraceId` and `lastOutput` (the same of the latest trace's output; both by the rule of trace previews). First trace: earliest start, ties by `traceId`; last trace: latest start, ties by `traceId` ascending. Session filter: `userId`, `from`, `to` (the session start). `findSessions` pages by `cursor` as the other lists; `getSession` returns every trace of the session (for a very large one, page `findTraces` with `filter.sessionId`)
- very large traces: `getTrace` returns every span with its text; for a trace of 100,000 spans that is hundreds of MB. `traceSpans` returns pages of rows with `spanId`, `parentSpanId`, `name`, `kind`, `model`, `startedAt`, `endedAt`, `hasError`, `inputTokens`, `outputTokens`, `cost` (the names and values of the span's fields; no text), in the order of `getTrace` (`startedAt`, then `spanId`), with the `count` of all spans of the trace. `getSpan` gets the text of one step. Each page reads the time of every span of the trace once, so for a whole trace use a large `limit`. All fields come from columns but `parentSpanId`, which is read from the stored span of each row of the page that has a parent
- export: `for await (const chunk of store.export({ filter }))` gives every span that matches (`{}` or nothing: every span; a time range is `{ filter: { from, to } }`), oldest first. Each `chunk` is a string of whole lines, each ended by `'\n'`, at most a few MB; the next chunk is made when the loop asks for it, so memory stays small for a store of any size. A line is one span as JSON, in the shape that `write` takes: `await store2.write(chunk.split('\n').filter(Boolean).map((l) => JSON.parse(l)))` loads it back. A line has no line break inside, also not U+2028, U+2029 or U+0085 (they are written as escapes), so `readline` reads one span per line. To a file: `await pipeline(Readable.from(store.export()), fs.createWriteStream('spans.ndjson'))`. The export reads the commit of the moment it starts (later writes and deletes are not in it) and keeps that commit's files open until the loop ends; `break` gives it up. A bad query is rejected when the loop starts. `exportScores` does the same for scores (a time range on `at`; in no promised order; the shape that `writeScores` takes)
- `limit` (search, findTraces, findSessions, traceSpans): default 50. `limit` (aggregate): default every row. `groupBy`: default `'all'`
- pages: give the `nextCursor` of a page as `cursor` to get the next one; `nextCursor` is `null` on the last page. Ties: `spanId`, then `traceId` (spans); `traceId` (traces); `sessionId` (sessions). A cursor is a position in the sort order (the key of the last row), not a saved result: each page is read as of its own call, and costs about as much as page 1 (no offset). A row whose sort key does not change is returned exactly once, in order, also while writes go on; a new row that sorts before the position (with `newest`: newer than page 1) is not returned and does not shift later pages; a new row that sorts after it comes on a later page. A trace whose start moves during the walk (an earlier span arrives) can come twice or not at all. A cursor given with another `sort`, or to another list, is an error, and so is a string that is not a cursor.
- previews: with `previewChars`, every row has `inputPreview` and `outputPreview`: the first `previewChars` characters of each span's `input` and `output` (search); of the root span's `input` and `output` (traces); a root with no input gives the input of the earliest span that has one (start, then span id), a root with no output gives the output of the span that ended last among those that have one (ties: earlier start, then smaller span id). Read from the stored spans: one stored span per search row; one per trace when its root has both texts. Without it, the rows have no such keys
- group key: the value, the bucket start, or `null` (groupBy `'all'`, or spans with no value). For an attribute the value can also be a number, `true` or `false`. Rows by key: `null`, then text, then `true` and `false`, then numbers. `key2` is in the row only with `thenBy`
- options: `durability` (`'none'`, `'os'`, `'disk'`), `commitInterval` (ms, `null` = no timer), `compression` (`'lz4'` or `{ zstd: 3 }`), `readOnly`, `retentionMs`, and the other `magpiedb` options
- retention: `dropBefore(cutoffMs)` removes every span with `startedAt` before the cutoff. The cutoff is rounded DOWN to a whole hour (the answer's `cutoff` is the time used), so the sums per hour stay exact. A trace with no span left goes with its summary and its scores (`tracesDropped`). A trace with spans on both sides keeps the later ones, and its summary is made again from them, so its start, its root and its sums can change (`tracesCut`). Session rows and sums are exact after it. The call commits what was written before it, then the drop, and resolves when the drop is durable. Old data goes as whole files (`segmentsRemoved`); the one file that crosses the cutoff keeps its old spans on disk, not in any answer, until all of it is old (if that is more than 7 days away, the file is written again without them when a third of it is old). With the option `retentionMs` the store calls `dropBefore(Date.now() - retentionMs)` itself, when it opens and then every 10 minutes: a span is gone at most 1 hour and 10 minutes after it got too old, plus the time of the drop, while the store is open. A store that is not open drops nothing
- deletes for privacy: `deleteTraces(what)` removes whole traces: every span, the summary and the scores. `{ userId }` is every trace that has a span of that user (a trace with spans of two users goes whole); `{ sessionId }` is every trace that has a span of that session; `{ traceIds: [...] }` is those traces (their scores also when a trace has no span); `{ filter }` is every trace that `findTraces` gives for that filter (a filter with no condition is an error). The call commits what was written before it, then the delete, and resolves when the delete is durable: from then on no list, count, sum, session, `getTrace`, `getScores` or text search gives the data. A crash leaves the store before the delete or after it, never between. A span that is written after the call stays, also of the same user: to keep a user out, refuse their spans before they reach the store. The bytes: a deleted span is hidden at once, but its text stays in its file until that file is written again (`segmentsWithDeleted` in the answer counts those files). `purgeDeleted()` writes those files again now and waits for it; with `segmentsWithDeleted: 0` in its answer, no file of the store holds data that was deleted before the call (the write log too: the call commits first). It costs the live spans of those files (`docsRewritten`): for a user with traces at all times, that is the whole store. So delete all users of one request first, then purge once. Copies outside the store folder (backups, S3) are not touched

Rules:

- A field the package does not know is an error, not ignored: a typo like `inputToken` must not lose data or widen a filter. `null` means "not set". So does `NaN`, because JSON turns it into `null`.
- Times are Unix milliseconds. A sum, a percentile or a whole-number group key above 2^53 is an error, because a JavaScript number cannot hold it exactly.
- One writer per folder. Other processes can open it with `{ readOnly: true }`.
- Call `close()`. It commits what is left and frees the folder.

## Build and test

Needs Rust (stable) and Node 24.

```sh
cd bindings/node
npm ci
npm run build    # release build: magpie.<platform>.node and binding.js
npm test         # node --test: test/store.test.mjs and the shared examples (test/examples.test.mjs)
node ../../bench/node/run.mjs dev   # the 8 benchmark checks; first run `node bench/gen.mjs dev` in the repo root
```

`.github/workflows/node-release.yml` (manual run) builds the package for macOS arm64 and x64, and Linux x64 and arm64 (glibc 2.17 or newer), and uploads each as a workflow artifact.
