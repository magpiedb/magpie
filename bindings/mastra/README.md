# magpiedb-mastra

A [Mastra](https://github.com/mastra-ai/mastra) observability store on Magpie. Mastra writes its spans and traces here, Mastra Studio reads them back, and you can find a span by a word from its input or output. Mastra's own DuckDB store cannot do that last part.

Private: for our own tests, never published (the package has `"private": true`).

It covers the tracing part of Mastra's `ObservabilityStorage` class (`packages/core/src/storage/domains/observability/base.ts`, read at Mastra commit `ca7ab94843bdb14086704dad149b54d275ed92ca`). It does not cover logs, metrics, scores or feedback (see "Gaps").

## Use

```ts
import { Mastra } from '@mastra/core';
import { MastraCompositeStore } from '@mastra/core/storage';
import { LibSQLStore } from '@mastra/libsql';
import { MagpieStore } from 'magpiedb-mastra';

const magpie = new MagpieStore({ path: './traces' }); // options: the magpiedb Store options
export const mastra = new Mastra({
  storage: new MastraCompositeStore({
    id: 'app',
    default: new LibSQLStore({ id: 'main', url: 'file:./mastra.db' }), // memory, workflows, ...
    domains: { observability: magpie.observability },
  }),
});
```

To mask private data before it is stored, give a mask policy in the options: `new MagpieStore({ path: './traces', options: { mask: { rules: [{ builtin: 'email' }, { builtin: 'secret' }] } } })`. The adapter hands the options to the Node package as they are (`bindings/node/README.md`, "masking private data": what is masked and what is not). Not tested through Mastra: the test of the option is in the Node package.

Checked: the same setup without the `default` store opens, and `mastra.getStorage().getStore('observability')` is the Magpie store. With `LibSQLStore` it is not tested.

Text search, through Mastra's own span query planner:

```ts
import { planSpanQuery } from '@mastra/core/storage';

const plan = planSpanQuery(
  { timeRange: { from, to }, where: { op: 'hasAllTokens', left: { path: 'input' }, right: { literal: 'refund' } } },
  { allowTokenSearch: true },
);
const { spans } = await magpie.observability.querySpans(plan);
```

## Methods

| Mastra method | how |
|---|---|
| `createSpan`, `batchCreateSpans` | `upsert`. A span sent again (at start, then at end) replaces itself. |
| `updateSpan`, `batchUpdateSpans`, `batchUpdateUnendedSpans` | read the trace, merge the update, `upsert`. Writes run one at a time. |
| `getTrace`, `getSpan`, `getSpans`, `getRootSpan`, `getStructure` (`getTraceLight`), `getBranch` | `getTrace` |
| `listTraces` (`listTracesLight`) | `search` on root spans + `count`; `findTraces` when `hasChildError` is set |
| `listBranches` | `search` on spans of the branch span types + `count` |
| `batchDeleteTraces` | `deleteTrace`. Tenant-scoped deletes are refused, as Mastra asks of stores without tenant columns. |
| `querySpans` | a subset, see below |
| `dangerouslyClearAll` | `findTraces` + `deleteTrace` until empty |

Reads see every write that returned: a read commits first when there are uncommitted writes.

Tracing strategies: `batch-with-updates` (preferred), `realtime`, `insert-only`. `insert-only` is the cheapest here: each span is written once, at its end, and no update reads the trace. But running spans do not show until they end.

## How fields map

| Mastra span field | Magpie span field |
|---|---|
| `traceId`, `spanId`, `parentSpanId`, `name` | same |
| `spanType` | `kind` |
| `startedAt`, `endedAt` | same, Unix ms |
| `userId`, `sessionId`, `environment`, `tags`, `model` | same |
| `serviceName` | `service` |
| `error` | `status: 'error'` and `error` = the error message (else `status` is `ok` when ended, `unset` when running) |
| `input`, `output` | readable text for search (`user: Hi`, `orderId: 1234`; the rules of magpie-server `to_text`) |
| entity, parent entity, root entity, `organizationId`, `resourceId`, `runId`, `threadId`, `requestId`, `source`, `experimentId`, `provider`, `outcome`, `stopReason` | `attributes.mastra.<field>`, exact match |
| `metadata`, `scope` | `attributes.mastra.metadata.<key>` = the value as JSON with sorted keys (values up to 1024 characters) |
| the whole record as written | `events[0]` = `{ name: 'mastra.span', record }`. Reads return this record, so every field reads back exactly. |

`attributes.mastra` also holds `ended`, `isEvent`, `branch` (span type is a branch type) and `tags`, for filters.

## How filters map (`listTraces`, `listBranches`)

| Mastra filter | Magpie filter |
|---|---|
| `startedAt` range | `from`, `to` (inclusive and exclusive ends are exact at ms) |
| `endedAt` range | checked here, after the read (slow path) |
| `spanType`, `traceId`, `userId`, `sessionId`, `environment`, `serviceName` | the Magpie field |
| entity fields, `organizationId`, `resourceId`, `runId`, `threadId`, `requestId`, `source`, `experimentId` | `attributes.mastra.<field>` |
| `metadata`, `scope` | one attribute condition per key, exact JSON equality |
| `tags` | one attribute condition per tag: all tags must be on the span |
| `status` | `success`: no error and ended; `error`: has error; `running`: no error and not ended |
| `hasChildError` | `findTraces` with `hasError` on the trace |
| a field set to `null` ("not set") | checked here, after the read (slow path) |
| a filter field this adapter does not know | refused with an error, not ignored |

Trace filters apply to the root span, as in Mastra. Default order: `startedAt` newest first. `endedAt` order (running spans first when descending) is the slow path.

Slow path: every match is read and checked in JavaScript. Correct, but its cost grows with the number of matches.

## querySpans

Completed spans that started in the time range, newest or oldest first, with Mastra's page cursor. Supported in `where`: `and`; `eq` on the string fields above; `status` `eq` `success` / `error`; `error` `exists` / `notExists`; `hasAllTokens` on `input`, `output`, `inputPreview`, `outputPreview`. Anything else (or, not, ne, in, ranges, `name` matches, `durationMs` or `model` order, ...) is refused with an error.

`getFeatures()` returns `[]`. So Mastra's server does not route Studio's span explorer here, where it would send predicates this subset refuses. Mastra's open-source server also never turns token search on (`packages/server/src/server/handlers/observability-shared.ts`: `spanQueryTokenSearch: false`), so today text search is a direct call (see "Use").

## Mastra tests

Run on 2026-11-29, macOS arm64, Node 24.11, `@mastra/core` 1.87.0-alpha.7, tests from Mastra commit `ca7ab94843bdb14086704dad149b54d275ed92ca` (no commit touched these tests or the core observability storage after that alpha was published). Command: `npm run test:mastra` (see "Build and test").

| Mastra suite (in `stores/_test-utils/src/domains/`) | tests | pass | fail |
|---|---|---|---|
| `createObservabilityTests` (`observability/index.ts`): the one `createTestSuite` runs for every Mastra store | 72 | 72 | 0 |
| `createObservabilityVNextTests` (`observability-vnext/index.ts`) | 143 | 24 | 119 |
| `createSpanQueryTests` (`observability-vnext/span-query.ts`) | 36 | 13 | 23 |
| this package: `test/search.test.ts` (`npm test`) | 3 | 3 | 0 |

In the first suite, 3 tests pass without checking anything, by Mastra's design: the two delta polling tests return early when a store does not declare `delta-polling`, and the feedback test returns early when `batchCreateFeedback` is not implemented.

Why the vNext tests fail (first error of each test):

| reason | tests |
|---|---|
| feedback methods not implemented | 42 |
| metrics methods not implemented | 33 |
| score methods not implemented | 32 |
| log methods not implemented | 7 |
| delta polling not supported | 5 |

The 24 that pass: span strategy, `listBranches` (6), `getBranch` (7), native span fields (2), `getStructure` / `getTraceLight` (2), `listTraces` (3), `getSpans`, `listTraces` default order. Plus 1 feedback test that only checks that an update of a missing record throws.

Why the `querySpans` tests fail:

| reason | tests |
|---|---|
| the test asserts a feature in `getFeatures()` (none declared) | 8 |
| order not supported: `endedAt`, `timeToFirstChunkMs`, `timeToFirstTokenMs` | 7 |
| predicate not supported: `name`, `not`, `gt`, `notExists` on `executionSource` | 7 |
| tenant identity (gap 4 below) | 1 |

Not run: `createThreadQueryTests`, `createPreviewTests` and the trace query / trace aggregate conformance cases. Their methods are not implemented.

## Gaps

1. Not implemented: logs, metrics, scores, feedback, delta polling, filter discovery (`getEntityNames`, `getTags`, ...), `queryTraces`, `aggregateTraces`, `aggregateSpans`, `queryThreads`. Magpie has scores, but Mastra scores are keyed by `scoreId` with many more fields; no mapping is written.
2. `querySpans` is a subset (see above).
3. Text search: Magpie matches each word in input or output. Mastra's `hasAllTokens` names one field and wants every word in that one field. So a query on `input` can also return a span whose output has the word, or whose words are split across both. Error text is not searchable.
4. A span is keyed by `traceId` + `spanId`. Mastra's span query also keys by `organizationId` and `resourceId`: two tenants that use the same trace and span id overwrite each other.
5. Input and output are stored twice: as readable text (for search) and as exact JSON (in the record event).
6. Slow path (every match is read): `endedAt` order, `endedAt` range, "field not set" (`null`) filters.
7. Each listed row reads its whole trace (`getTrace`): Magpie has no "get one span".
8. Page N reads (N + 1) x perPage matches: Magpie `search` has no offset.
9. With `hasChildError`, `listTraces` sorts by trace start (earliest span), not root start. They differ only when a child starts before its root.
10. `metadata` / `scope` filter values longer than 1024 characters as JSON are refused (not indexed).
11. Not tested: a real Mastra app with its storage exporter end to end, Mastra Studio, speed, Linux.

Changes in `magpiedb` (the crate and the Node package) that would close gaps 3 and 5 to 8: a text filter on one field; a stored-only payload field (or index-only text); sort by `endedAt` and range on it; a "not set" filter; an offset or a cursor in `search`; get spans by (`traceId`, `spanId`).

## Build and test

```sh
(cd ../node && npm ci && npm run build)        # the native Magpie package
npm install
npm run build                                  # tsc -> dist/
npm test                                       # the word search test
git clone --depth 1 https://github.com/mastra-ai/mastra /tmp/mastra-src
MASTRA_SRC=/tmp/mastra-src npm run test:mastra # copies Mastra's tests to test/.mastra-suite, runs them
```

Tests use `durability: 'none'` and no commit timer, and delete their stores.
