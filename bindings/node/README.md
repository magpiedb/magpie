# magpiedb

**A trace store for AI agents, inside your Node.js app.** Search every prompt and reply, find whole agent runs, and add up tokens and cost. Like SQLite, it needs no server: your data is one folder.

[Docs](https://docs.magpiedb.com/library-quickstart) · [API reference](https://docs.magpiedb.com/libraries/node) · [GitHub](https://github.com/magpiedb/magpie) · [Changelog](https://github.com/magpiedb/magpie/blob/main/CHANGELOG.md)

## Install

```sh
npm install magpiedb
```

Node.js 18 or newer, on macOS (arm64, x64) or Linux with glibc (x64, arm64). On Windows and Alpine, [build it from source](https://docs.magpiedb.com/install#build-from-source).

## Quick start

Save this as `app.mjs`. It stores one agent run with a tool that failed, then finds the run by a word of the prompt.

```js
import { Store } from 'magpiedb'

const now = Date.now()
const store = await Store.open('traces')

await store.upsert([
  { traceId: 'run-1', spanId: 'agent', kind: 'agent_run', startedAt: now, input: 'Please refund my order' },
  { traceId: 'run-1', spanId: 'tool', parentSpanId: 'agent', kind: 'tool_call', startedAt: now, error: 'timeout' },
])
await store.commit() // now it can be found

const found = await store.findTraces({ anySpan: [{ text: { words: 'refund' } }] })
for (const run of found.traces) {
  console.log(run.traceId, run.spanCount, 'steps,', run.errorCount, 'failed')
}
await store.close()
```

```sh
node app.mjs
```

```text
run-1 2 steps, 1 failed
```

## More questions you can ask

Put these before `await store.close()`:

```js
// Which steps say "refund policy"?
await store.search({ filter: { text: { phrase: 'refund policy' } } })

// In which runs did a tool fail?
await store.findTraces({ anySpan: [{ kind: 'tool_call', hasError: true }] })

// How many tokens did each model use?
await store.aggregate({ groupBy: { field: 'model' }, metrics: ['totalTokens', 'costNanos'] })
```

## What it does

| You want to | Read |
|---|---|
| Write steps, and update them when they end | [Write spans](https://docs.magpiedb.com/libraries/write-spans) |
| Search text, find runs, add up tokens and cost | [Query from your app](https://docs.magpiedb.com/libraries/query) |
| See why runs fail, or compare two runs | [Why](https://docs.magpiedb.com/queries/why), [Diff](https://docs.magpiedb.com/queries/diff) |
| Keep conversations and scores | [Sessions and scores](https://docs.magpiedb.com/libraries/sessions-scores) |
| Hide private data before it is stored | [Masking](https://docs.magpiedb.com/libraries/write-spans#mask-private-data) |
| Delete the data of a user, or old data | [Delete and maintain](https://docs.magpiedb.com/libraries/delete-maintenance) |

## Good to know

- **One writer.** One process writes to a store folder. Others can open it with `{ readOnly: true }`.
- **Searchable after a commit.** Call `commit()`, or wait: the store commits by itself after 0.5 s (in a big load, 10 s at most).
- **Off the main thread.** Calls return a Promise, and the engine works on a worker thread.
- **Long text that repeats can be stored once.** An agent sends the same history with each call. When long texts of one trace share enough, the store keeps the shared part one time. You read every text back whole. `{ pieces: false }` turns this off.
- **Many apps or machines?** Send OpenTelemetry traces to [`magpie-server`](https://docs.magpiedb.com/quickstart). It uses the same engine.

All limits: [docs.magpiedb.com/limits](https://docs.magpiedb.com/limits).

## License

Apache-2.0
