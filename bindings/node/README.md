# @magpie/node

The Node.js package of `magpie-core`: a trace store for AI agents in one folder. Full-text search over span input and output, whole-trace queries, and sums. Built with napi-rs.

Not on npm yet: the name and license are not decided (ANU-14).

## Example

```js
import { Store } from '@magpie/node'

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
| `commit()` | operation stamp. Writes become searchable. | |
| `search({ filter, sort, limit })` | `[{ traceId, spanId, startedAt }]` | Q2 |
| `count(filter)` | number of spans | Q1, Q3, Q8 |
| `getTrace(traceId)` | every span, every field | Q4 |
| `getScores(traceId)` | every score of the trace | |
| `findTraces({ filter, anySpan, anyScore, sort, limit })` | `{ count, traces: [summary] }` | Q5, Q7 |
| `aggregate({ filter, groupBy, metrics, percentiles, sort, limit })` | `[{ key, count, sums, percentiles }]` | Q6 |
| `spanCount()`, `traceCount()`, `segmentCount()`, `diskBytes()` | number | |
| `refresh()` | Read-only stores: pick up new commits now (they also do it on their own). | |
| `close()` | Commits, waits for merges, frees the folder for another writer. | |

Names are the camelCase names of the `magpie-core` fields (`traceId`, `startedAt`, `inputTokens`, `anySpan`, `hasError`). The shapes are the `magpie-core` JSON shapes, the same as in the `magpie-server` query API; `testdata/query-examples.json` has examples with their answers, and both test suites run them. Shapes that are not plain values:

- text: `{ words: 'refund policy' }` (every word) or `{ phrase: 'refund policy' }` (the words in this order)
- sort: `'newest'` (default) or `'oldest'`
- groupBy: `'all'`, `{ field: 'model' }` (also `traceId`, `kind`, `userId`, `sessionId`, `name`), `{ time: { bucketMs: 3600000 } }`
- metrics (exact sums): `'inputTokens'`, `'outputTokens'`, `'totalTokens'`, `'costNanos'`, `'durationMs'`, `'errorCount'` (failed spans)
- percentiles of span duration: `[{ p: 95 }, { p: 99.9, approx: true }]`. Exact by the nearest-rank rule; `approx` is a sketch, at most 1% off. Spans that have not ended do not count; a group where none has ended gets `null`. `percentiles` is in the row only when the query asks for some
- aggregate sort: `{ by: 'count' }`, `{ by: { sum: 0 } }` (the row's `sums[0]`), `{ by: { percentile: 0 } }`; `order` `'desc'` (default) or `'asc'`. Ties by key; `null` values last. With `limit`: top-N, e.g. the 10 users with the highest cost
- attributes filter: `[['user.plan', 'pro']]` (pairs of path and value) or `{ 'user.plan': 'pro' }`
- `limit` (search, findTraces): default 50. `limit` (aggregate): default every row. `groupBy`: default `'all'`
- group key: the value, the bucket start, or `null` (groupBy `'all'`, or spans with no value)
- options: `durability` (`'none'`, `'os'`, `'disk'`), `commitInterval` (ms, `null` = no timer), `compression` (`'lz4'` or `{ zstd: 3 }`), `readOnly`, and the other `magpie-core` options

Rules:

- A field the package does not know is an error, not ignored: a typo like `inputToken` must not lose data or widen a filter. `null` means "not set". So does `NaN`, because JSON turns it into `null`.
- Times are Unix milliseconds. A sum or percentile above 2^53 is an error, because a JavaScript number cannot hold it exactly.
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
