// npm test   (after `npm run build`)
import { test, after } from 'node:test'
import assert from 'node:assert/strict'
import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import { Store } from '../index.js'

const root = fs.mkdtempSync(path.join(os.tmpdir(), 'magpie-node-test-'))
after(() => fs.rmSync(root, { recursive: true, force: true }))
let n = 0
const newDir = () => path.join(root, `s${n++}`)
// No write log and no timer: the tests commit when they want, and do few disk flushes (AGENTS.md rule 2).
const quiet = { durability: 'none', commitInterval: null }

// 3 traces, 7 spans. Expected answers below are worked out by hand from these.
const spans = () => [
  { traceId: 't1', spanId: 'r1', name: 'chat', kind: 'agent_run', userId: 'u1', sessionId: 's1', service: 'api',
    environment: 'prod', tags: ['beta'], startedAt: 1000, endedAt: 5000, input: 'please refund my order', output: 'refund policy applies' },
  { traceId: 't1', spanId: 'm1', parentSpanId: 'r1', kind: 'model_generation', model: 'gpt-x', userId: 'u1', sessionId: 's1',
    startedAt: 1100, endedAt: 1600, inputTokens: 100, outputTokens: 50, cost: 0.0015,
    input: 'what is the refund policy', output: 'the refund policy is thirty days' },
  { traceId: 't1', spanId: 'tl1', parentSpanId: 'r1', name: 'lookup', kind: 'tool_call', userId: 'u1', sessionId: 's1',
    startedAt: 1700, endedAt: 1900, status: 'error', error: 'timeout', input: 'lookup order',
    attributes: { user: { plan: 'pro' }, retries: 2 }, events: [{ name: 'retry' }] },
  { traceId: 't2', spanId: 'r2', kind: 'agent_run', userId: 'u2', startedAt: 2000, endedAt: 3000, input: 'hello world' },
  { traceId: 't2', spanId: 'm2', parentSpanId: 'r2', kind: 'model_generation', model: 'gpt-y', userId: 'u2',
    startedAt: 2100, endedAt: 2600, inputTokens: 10, outputTokens: 5, cost: 0.0001, input: 'policy refund' },
  { traceId: 't3', spanId: 'r3', kind: 'agent_run', userId: 'u1', startedAt: 3000, input: 'refund' },
  { traceId: 't3', spanId: 'tl3', parentSpanId: 'r3', kind: 'tool_call', userId: 'u1', startedAt: 3100, endedAt: 3200, input: 'refund lookup' },
]

async function filled() {
  const s = await Store.open(newDir(), quiet)
  assert.equal(await s.write(spans()), 7)
  await s.commit()
  return s
}

test('open, write, commit, counts, getTrace returns every field', async () => {
  const s = await filled()
  assert.equal(await s.spanCount(), 7)
  assert.equal(await s.traceCount(), 3)
  assert.ok((await s.segmentCount()) >= 1)
  assert.ok((await s.diskBytes()) > 0)
  const t1 = await s.getTrace('t1')
  assert.deepEqual(t1.map((x) => x.spanId), ['r1', 'm1', 'tl1'])
  assert.deepEqual(t1[2], {
    traceId: 't1', spanId: 'tl1', parentSpanId: 'r1', name: 'lookup', kind: 'tool_call', model: null, userId: 'u1',
    sessionId: 's1', service: null, environment: null, tags: [], startedAt: 1700, endedAt: 1900, inputTokens: 0,
    outputTokens: 0, cost: null, status: 'error', error: 'timeout', input: 'lookup order', output: '',
    attributes: { user: { plan: 'pro' }, retries: 2 }, events: [{ name: 'retry' }],
  })
  assert.equal(t1[1].cost, 0.0015)
  assert.deepEqual(t1[0].tags, ['beta'])
  assert.deepEqual(await s.getTrace('nope'), [])
  await s.close()
})

test('write appends, upsert replaces', async () => {
  const s = await Store.open(newDir(), quiet)
  const start = { traceId: 't', spanId: 'a', kind: 'agent_run', startedAt: 10 }
  await s.upsert([start])
  await s.commit()
  await s.upsert([{ ...start, endedAt: 20, output: 'done', inputTokens: 3 }])
  await s.commit()
  assert.equal(await s.spanCount(), 1)
  const [got] = await s.getTrace('t')
  assert.equal(got.endedAt, 20)
  assert.equal(got.output, 'done')
  assert.equal(got.inputTokens, 3)
  await s.write([start])
  await s.commit()
  assert.equal(await s.spanCount(), 2, 'write does not look for an older version')
  await s.close()
})

test('scores: write, replace, getScores, findTraces anyScore', async () => {
  const s = await filled()
  await s.writeScores([
    { traceId: 't1', name: 'quality', value: 0.9, at: 1 },
    { traceId: 't2', name: 'quality', value: 0.2, at: 1, source: 'human', label: 'fail', comment: 'wrong' },
    { traceId: 't1', spanId: 'm1', name: 'hallucination', value: 1, at: 2 },
  ])
  await s.commit()
  assert.equal(await s.writeScores([{ traceId: 't1', name: 'quality', value: 0.4, at: 3 }]), 1)
  await s.commit()
  assert.deepEqual(await s.getScores('t1'), [
    { traceId: 't1', spanId: 'm1', name: 'hallucination', value: 1, label: null, source: null, comment: null, at: 2 },
    { traceId: 't1', spanId: null, name: 'quality', value: 0.4, label: null, source: null, comment: null, at: 3 },
  ])
  const ids = async (anyScore) => (await s.findTraces({ anyScore, limit: 10 })).traces.map((t) => t.traceId)
  assert.deepEqual(await ids([{ name: 'quality', min: 0.3 }]), ['t1'])
  assert.deepEqual(await ids([{ name: 'quality', max: 0.3 }]), ['t2'])
  assert.deepEqual(await ids([{ name: 'quality', label: 'fail', source: 'human' }]), ['t2'])
  assert.deepEqual(await ids([{ name: 'quality' }, { name: 'hallucination' }]), ['t1'])
  await s.close()
})

test('dropBefore removes old spans by whole hours; retentionMs does it on a timer', async () => {
  const H = 3_600_000
  const s = await Store.open(newDir(), quiet)
  // old: both spans in hour 0. cut: one span in hour 0, one in hour 1. kept: hour 2.
  await s.write([
    { traceId: 'old', spanId: 'r', kind: 'agent_run', startedAt: 5, sessionId: 's1', inputTokens: 1 },
    { traceId: 'old', spanId: 'c', parentSpanId: 'r', kind: 'tool_call', startedAt: H - 1 },
    { traceId: 'cut', spanId: 'r', kind: 'agent_run', startedAt: 10, sessionId: 's1', inputTokens: 2 },
    { traceId: 'cut', spanId: 'c', parentSpanId: 'r', kind: 'tool_call', startedAt: H, inputTokens: 4 },
    { traceId: 'kept', spanId: 'r', kind: 'agent_run', startedAt: 2 * H, sessionId: 's1', inputTokens: 8 },
  ])
  await s.writeScores([{ traceId: 'old', name: 'q', value: 1, at: 1 }, { traceId: 'cut', name: 'q', value: 1, at: 1 }])
  // No commit before it: the drop commits. The cutoff goes down to the hour line at 1 h.
  assert.deepEqual(await s.dropBefore(2 * H - 1), { cutoff: H, spansDropped: 3, tracesDropped: 1, tracesCut: 1, segmentsRemoved: 0 })
  assert.deepEqual([await s.spanCount(), await s.traceCount()], [2, 2])
  assert.deepEqual([await s.getTrace('old'), await s.getScores('old')], [[], []])
  assert.equal((await s.getScores('cut')).length, 1)
  const { traces } = await s.findTraces({ sort: 'oldest' })
  assert.deepEqual(traces.map((t) => [t.traceId, t.rootSpanId, t.startedAt, t.spanCount, t.inputTokens]), [['cut', 'c', H, 1, 4], ['kept', 'r', 2 * H, 1, 8]])
  assert.deepEqual((await s.findSessions({})).sessions.map((x) => [x.sessionId, x.traceCount, x.firstTraceId]), [['s1', 1, 'kept']])
  assert.deepEqual((await s.aggregate({ groupBy: { time: { bucketMs: H } }, metrics: ['inputTokens'] })).map((r) => [r.key, r.count, r.sums]), [[H, 1, [4]], [2 * H, 1, [8]]])
  await assert.rejects(s.dropBefore(1.5), /whole number of milliseconds/)
  await assert.rejects(s.dropBefore('yesterday'), /whole number of milliseconds/)
  await s.close()

  // The timer: with 2 h of retention, a span from 3 h ago goes when the store opens; a span from now stays.
  const dir = newDir()
  const now = Date.now()
  const w = await Store.open(dir, quiet)
  await w.write([{ traceId: 'a', spanId: 'r', kind: 'agent_run', startedAt: now - 3 * H - 1 }, { traceId: 'b', spanId: 'r', kind: 'agent_run', startedAt: now }])
  await w.close()
  const r = await Store.open(dir, { ...quiet, retentionMs: 2 * H })
  for (let i = 0; (await r.spanCount()) !== 1; i++) {
    assert.ok(i < 500, 'the old span is still there after 10 s')
    await new Promise((done) => setTimeout(done, 20))
  }
  assert.deepEqual((await r.findTraces({})).traces.map((t) => t.traceId), ['b'])
  await r.close()
  await assert.rejects(Store.open(newDir(), { retentionMs: -1 }), /invalid value: integer `-1`/)
})

test('deleteTrace removes spans, scores and summary', async () => {
  const s = await filled()
  await s.writeScores([{ traceId: 't2', name: 'q', value: 1, at: 1 }])
  await s.commit()
  await s.deleteTrace('t2')
  await s.commit()
  assert.equal(await s.spanCount(), 5)
  assert.equal(await s.traceCount(), 2)
  assert.deepEqual(await s.getTrace('t2'), [])
  assert.deepEqual(await s.getScores('t2'), [])
  await s.close()
})

test('search: words, phrase, sort, limit', async () => {
  const s = await filled()
  const ids = async (q) => (await s.search(q)).map((h) => h.spanId)
  assert.deepEqual(await ids({ filter: { text: { words: 'refund' } }, limit: 3 }), ['tl3', 'r3', 'm2'])
  assert.deepEqual(await ids({ filter: { text: { words: 'refund' } }, sort: 'oldest', limit: 2 }), ['r1', 'm1'])
  assert.deepEqual(await ids({ filter: { text: { phrase: 'refund policy' } }, limit: 10 }), ['m1', 'r1'])
  assert.deepEqual(await s.search({ filter: { kind: 'tool_call' }, sort: 'newest', limit: 1 }), [
    { traceId: 't3', spanId: 'tl3', startedAt: 3100 },
  ])
  assert.deepEqual(await s.search({ limit: 0 }), [])
  await s.close()
})

test('count: every filter field', async () => {
  const s = await filled()
  const cases = [
    [undefined, 7], [{}, 7],
    [{ text: { words: 'refund' } }, 5], [{ text: { words: 'refund policy' } }, 3], [{ text: { phrase: 'refund policy' } }, 2],
    [{ traceId: 't2' }, 2], [{ kind: 'tool_call' }, 2], [{ model: 'gpt-x' }, 1], [{ userId: 'u1' }, 5],
    [{ sessionId: 's1' }, 3], [{ name: 'lookup' }, 1], [{ service: 'api' }, 1], [{ environment: 'prod' }, 1],
    [{ tag: 'beta' }, 1], [{ hasError: true }, 1], [{ hasError: false }, 6], [{ from: 2000, to: 3000 }, 2],
    [{ rootOnly: true }, 3], [{ attributes: [['user.plan', 'pro']] }, 1], [{ attributes: [['retries', 2]] }, 1],
    [{ attributes: [['user.plan', 'free']] }, 0], [{ text: { words: 'refund' }, kind: 'tool_call', from: 3000 }, 1],
    [{ kind: 'agent_run', model: null, rootOnly: null }, 3],
  ]
  for (const [f, want] of cases) assert.equal(await s.count(f), want, JSON.stringify(f))
  await s.close()
})

test('findTraces: every trace filter field, anySpan joins, sort, limit, summaries', async () => {
  const s = await filled()
  const ids = async (q) => (await s.findTraces({ limit: 10, ...q })).traces.map((t) => t.traceId)
  assert.deepEqual(await ids({}), ['t3', 't2', 't1'])
  assert.deepEqual(await ids({ filter: { userId: 'u1' } }), ['t3', 't1'])
  assert.deepEqual(await ids({ filter: { traceId: 't2' } }), ['t2'])
  assert.deepEqual(await ids({ filter: { sessionId: 's1' } }), ['t1'])
  assert.deepEqual(await ids({ filter: { name: 'chat' } }), ['t1'])
  assert.deepEqual(await ids({ filter: { hasError: true } }), ['t1'])
  assert.deepEqual(await ids({ filter: { hasError: false } }), ['t3', 't2'])
  assert.deepEqual(await ids({ filter: { from: 2000 } }), ['t3', 't2'])
  assert.deepEqual(await ids({ filter: { to: 2000 } }), ['t1'])
  assert.deepEqual(await ids({ filter: { tag: 'beta', service: 'api', environment: 'prod' } }), ['t1'])
  assert.deepEqual(await ids({ anySpan: [{ kind: 'tool_call', hasError: true }, { kind: 'model_generation', model: 'gpt-x' }] }), ['t1'])
  assert.deepEqual(await ids({ anySpan: [{ kind: 'tool_call', hasError: true }, { model: 'gpt-y' }] }), [])
  assert.deepEqual(await ids({ anySpan: [{ text: { words: 'hello' } }] }), ['t2'])
  assert.deepEqual(await ids({ sort: 'oldest', limit: 2 }), ['t1', 't2'])
  assert.deepEqual(await s.findTraces({ limit: 0 }), { count: 3, traces: [], nextCursor: null })
  const l = await s.findTraces({ filter: { traceId: 't1' }, limit: 1 })
  assert.deepEqual(l, {
    count: 1,
    traces: [{ traceId: 't1', rootSpanId: 'r1', startedAt: 1000, endedAt: 5000, name: 'chat', userId: 'u1', sessionId: 's1',
      spanCount: 3, errorCount: 1, inputTokens: 100, outputTokens: 50, costNanos: 1500000 }],
    nextCursor: null,
  })
  const [t3] = (await s.findTraces({ filter: { traceId: 't3' }, limit: 1 })).traces
  assert.equal(t3.endedAt, 3200)
  assert.equal(t3.name, null)
  await s.close()
})

test('aggregate: all, field, time; every metric; exact sums', async () => {
  const s = await filled()
  const metrics = ['inputTokens', 'outputTokens', 'totalTokens', 'costNanos', 'durationMs']
  assert.deepEqual(await s.aggregate({ groupBy: 'all', metrics }), [{ key: null, count: 7, sums: [110, 55, 165, 1600000, 6300] }])
  assert.deepEqual(await s.aggregate({ filter: { kind: 'model_generation' }, groupBy: { field: 'model' }, metrics: ['totalTokens'] }), [
    { key: 'gpt-x', count: 1, sums: [150] },
    { key: 'gpt-y', count: 1, sums: [15] },
  ])
  assert.deepEqual((await s.aggregate({ groupBy: { field: 'model' } }))[0], { key: null, count: 5, sums: [] }, 'spans with no model')
  assert.deepEqual(await s.aggregate({ groupBy: { field: 'userId' }, metrics: ['inputTokens'] }), [
    { key: 'u1', count: 5, sums: [100] },
    { key: 'u2', count: 2, sums: [10] },
  ])
  assert.deepEqual(await s.aggregate({ filter: { rootOnly: true }, groupBy: { time: { bucketMs: 1000 } } }), [
    { key: 1000, count: 1, sums: [] },
    { key: 2000, count: 1, sums: [] },
    { key: 3000, count: 1, sums: [] },
  ])
  for (const field of ['traceId', 'kind', 'sessionId', 'name']) {
    const rows = await s.aggregate({ groupBy: { field } })
    assert.equal(rows.reduce((a, r) => a + r.count, 0), 7, field)
  }
  await s.close()
})

test('aggregate: a time series per value (thenBy), tags, attributes, percentiles of cost and tokens', async () => {
  const s = await filled()
  // sort and limit pick the series: u1 has the highest cost over all buckets, and comes with every bucket it is in
  assert.deepEqual(await s.aggregate({ groupBy: { time: { bucketMs: 1000 } }, thenBy: { field: 'userId' }, metrics: ['costNanos'], sort: { by: { sum: 0 } }, limit: 1 }), [
    { key: 1000, key2: 'u1', count: 3, sums: [1500000] },
    { key: 3000, key2: 'u1', count: 2, sums: [0] },
  ])
  assert.deepEqual(await s.aggregate({ groupBy: { attribute: 'retries' } }), [{ key: null, count: 6, sums: [] }, { key: 2, count: 1, sums: [] }])
  assert.deepEqual(await s.aggregate({ filter: { kind: 'model_generation' }, percentiles: [{ p: 50, of: 'costNanos' }, { p: 100, of: 'totalTokens' }] }), [
    { key: null, count: 2, sums: [], percentiles: [100000, 150] },
  ])
  await s.close()

  const t = await Store.open(newDir(), quiet)
  const span = (spanId, tags, attributes) => ({ traceId: 't', spanId, kind: 'k', startedAt: 1, tags, attributes })
  await t.write([span('a', ['x', 'y'], { n: 2 ** 53 + 2, ok: true }), span('b', ['x', 'x'], { n: 1.5, ok: false }), span('c', [], null)])
  await t.commit()
  // a span with two tags is in two groups (4 in all for 3 spans); a tag given twice counts once
  assert.deepEqual(await t.aggregate({ groupBy: { field: 'tag' } }), [
    { key: null, count: 1, sums: [] },
    { key: 'x', count: 2, sums: [] },
    { key: 'y', count: 1, sums: [] },
  ])
  // the key keeps its type
  assert.deepEqual(await t.aggregate({ groupBy: { attribute: 'ok' } }), [
    { key: null, count: 1, sums: [] },
    { key: false, count: 1, sums: [] },
    { key: true, count: 1, sums: [] },
  ])
  assert.deepEqual(await t.aggregate({ filter: { not: { tag: 'y' } }, groupBy: { attribute: 'n' } }), [{ key: null, count: 1, sums: [] }, { key: 1.5, count: 1, sums: [] }])
  // a whole-number key above 2^53 would come back rounded: refused
  await assert.rejects(t.aggregate({ groupBy: { attribute: 'n' } }), /9007199254740994 is larger than 2\^53/)
  await t.close()
})

test('read-only open sees commits and refuses writes; a second writer is refused', async () => {
  const dir = newDir()
  const w = await Store.open(dir, quiet)
  await w.write(spans().slice(0, 3))
  await w.commit()
  const r = await Store.open(dir, { readOnly: true })
  assert.equal(await r.count(), 3)
  await assert.rejects(r.write(spans()), /store is read-only/)
  await assert.rejects(r.commit(), /store is read-only/)
  await assert.rejects(Store.open(dir, quiet))
  await w.write(spans().slice(3))
  await w.commit()
  await r.refresh()
  assert.equal(await r.count(), 7)
  await r.close()
  await w.close()
})

test('close: later calls are rejected, close twice is fine, data survives a reopen', async () => {
  const dir = newDir()
  const s = await Store.open(dir, quiet)
  await s.write(spans())
  await s.close() // commits
  await assert.rejects(s.count(), /store is closed/)
  await assert.rejects(s.write(spans()), /store is closed/)
  await s.close()
  const again = await Store.open(dir, quiet)
  assert.equal(await again.spanCount(), 7)
  await again.close()
})

test('options: commit timer, lz4, zstd level, durability os', async () => {
  const s = await Store.open(newDir(), { durability: 'os', commitInterval: 20, compression: 'lz4', indexingThreads: 2 })
  await s.write(spans())
  const until = Date.now() + 10_000
  while ((await s.count()) !== 7 && Date.now() < until) await new Promise((r) => setTimeout(r, 20))
  assert.equal(await s.count(), 7, 'the commit timer made the spans searchable')
  await s.close()
  const z = await Store.open(newDir(), { ...quiet, compression: { zstd: 1 }, clusterByTrace: true, maxQueuedBytes: 1 << 20,
    writerHeapBytes: 64 << 20, finalSegmentBytes: 1 << 20, traceCacheSpans: 10 })
  await z.write(spans())
  await z.commit()
  assert.equal(await z.count({ text: { words: 'refund' } }), 5)
  await z.close()
})

test('errors: invalid input is a rejected Promise with the error text, and the store still works', async () => {
  const s = await filled()
  const bad = [
    [() => s.write([{ traceId: '', spanId: 'x', kind: 'k', startedAt: 1 }]), /invalid span: trace_id, span_id and kind must not be empty/],
    [() => s.write([{ traceId: 't', spanId: 'x', kind: 'k', startedAt: 5, endedAt: 1 }]), /invalid span: ended_at is before started_at/],
    [() => s.write([{ traceId: 't', spanId: 'x', kind: 'k', startedAt: 1, inputToken: 5 }]), /span 0: unknown field `inputToken`/],
    [() => s.write([{ traceId: 't', spanId: 'x', kind: 'k' }]), /span 0: missing field `startedAt`/],
    [() => s.write([{ traceId: 't', spanId: 'x', kind: 'k', startedAt: 1.5 }]), /span 0: invalid type/],
    [() => s.write([{ traceId: 't', spanId: 'x', kind: 'k', startedAt: 1, inputTokens: -1 }]), /span 0: invalid value/],
    [() => s.write([{ traceId: 't', spanId: 'x', kind: 'k', startedAt: 1, status: 'broken' }]), /unknown variant `broken`/],
    [() => s.write([{ traceId: 't', spanId: 'x', kind: 'k', startedAt: 1, attributes: [1] }]), /attributes must be a JSON object/],
    [() => s.write([{ traceId: 't', spanId: 'x', kind: 'k', startedAt: 1, inputTokens: 1n }]), /BigInt/],
    [() => s.write('spans'), /expected an array of span objects/],
    [() => s.write(), /expected an array of span objects/],
    [() => s.writeScores([{ traceId: 't', name: 'q', value: 1 }]), /score 0: missing field `at`/],
    [() => s.writeScores([{ traceId: 't', name: '', value: 1, at: 1 }]), /invalid span: score: trace_id and name must not be empty/],
    [() => s.count({ userID: 'u1' }), /unknown field `userID`/],
    [() => s.count({ text: 'refund' }), /unknown variant `refund`/],
    [() => s.count({ attributes: [['a', { b: 1 }]] }), /invalid query/],
    [() => s.search(), /invalid type: null, expected struct SearchQuery/],
    [() => s.search({ sort: 'up', limit: 1 }), /unknown variant `up`/],
    [() => s.search({ limit: -1 }), /invalid value/],
    [() => s.findTraces({ anySpan: [{ kind: 'x', bogus: 1 }], limit: 1 }), /unknown field `bogus`/],
    [() => s.findTraces({ anyScore: [{ min: 1 }], limit: 1 }), /missing field `name`/],
    [() => s.aggregate({ groupBy: { time: { bucketMs: 0 } } }), /invalid query: bucket_ms must be > 0/],
    [() => s.aggregate({ groupBy: { field: 'cost' } }), /unknown variant `cost`/],
    [() => s.aggregate({ groupBy: 'all', metrics: ['tokens'] }), /unknown variant `tokens`/],
    [() => s.getTrace(5), /invalid type: integer `5`, expected a string/],
    [() => Store.open(newDir(), { readonly: true }), /unknown field `readonly`/],
    [() => Store.open(newDir(), { compression: { zstd: 99 } }), /zstd level must be 1 to 22/],
    [() => Store.open(newDir(), { durability: 'fast' }), /unknown variant `fast`/],
    [() => Store.open(undefined), /path must be a string/],
    [() => Store.open(''), /path must not be empty/],
  ]
  for (const [call, re] of bad) await assert.rejects(call, re)
  assert.throws(() => new Store(), /use Store.open/)
  assert.equal(await s.spanCount(), 7, 'nothing was written by the bad calls')
  assert.equal(await s.write([{ traceId: 't9', spanId: 'a', kind: 'k', startedAt: 1, name: null, tags: null }]), 1, 'null = not set')
  await s.commit()
  assert.equal(await s.spanCount(), 8)
  await s.close()
})

test('calls run concurrently and every call returns a Promise', async () => {
  const s = await filled()
  const p = s.count()
  assert.ok(p instanceof Promise)
  const all = await Promise.all([p, ...Array.from({ length: 50 }, (_, i) => s.count({ text: { words: i % 2 ? 'refund' : 'policy' } }))])
  assert.equal(all[0], 7)
  assert.equal(all[1], 3) // i = 0: 'policy'
  await s.close()
})

test('a long call does not block the JavaScript thread', async () => {
  const s = await Store.open(newDir(), quiet)
  const text = 'word '.repeat(200)
  await s.write(Array.from({ length: 5000 }, (_, i) => ({ traceId: `t${i % 50}`, spanId: `s${i}`, kind: 'k', startedAt: i, input: text })))
  // If commit ran on this thread, no setImmediate callback could run before it resolves.
  let ticks = 0
  let done = false
  const tick = () => { if (!done) { ticks++; setImmediate(tick) } }
  setImmediate(tick)
  await s.commit()
  done = true
  assert.ok(ticks > 0, `event loop ticks during commit: ${ticks}`)
  assert.equal(await s.spanCount(), 5000)
  await s.close()
})
