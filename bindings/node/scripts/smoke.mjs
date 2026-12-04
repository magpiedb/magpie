// A smoke test of an INSTALLED magpiedb package: run it from a folder where `npm install` put magpiedb (a release
// tarball, or the registry after a publish). It opens a new store in a temporary folder, writes two spans, commits,
// searches, finds the trace, and checks every answer. Exit 1 on a wrong answer.
//
//   cd <a new folder> && npm install <magpiedb tarball> <platform tarball> && node <repo>/bindings/node/scripts/smoke.mjs
import { createRequire } from 'node:module'
import { mkdtempSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

// The package is resolved from the working folder (its node_modules), never from this checkout.
const { Store } = createRequire(join(process.cwd(), 'noop.js'))('magpiedb')
const dir = mkdtempSync(join(tmpdir(), 'magpiedb-smoke-'))
const check = (what, got, want) => {
  if (JSON.stringify(got) !== JSON.stringify(want)) {
    console.error(`smoke: ${what}: got ${JSON.stringify(got)}, want ${JSON.stringify(want)}`)
    process.exit(1)
  }
}
try {
  const store = await Store.open(join(dir, 'traces'))
  const now = Date.now()
  check('write', await store.write([
    { traceId: 't1', spanId: 's1', kind: 'agent_run', startedAt: now, input: 'please refund my order' },
    { traceId: 't1', spanId: 's2', parentSpanId: 's1', kind: 'tool_call', startedAt: now + 1, error: 'timeout' },
  ]), 2)
  await store.commit()
  check('count', await store.count({ text: { words: 'refund' } }), 1)
  check('search', (await store.search({ filter: { text: { phrase: 'refund my order' } }, limit: 10 })).map((r) => r.spanId), ['s1'])
  const failed = await store.findTraces({ anySpan: [{ kind: 'tool_call', hasError: true }], limit: 10 })
  check('findTraces', [failed.count, failed.traces.map((t) => t.traceId)], [1, ['t1']])
  check('spanCount', await store.spanCount(), 2)
  await store.close()
  console.log(`smoke: ok (magpiedb from ${createRequire(join(process.cwd(), 'noop.js')).resolve('magpiedb')})`)
} finally {
  rmSync(dir, { recursive: true, force: true })
}
