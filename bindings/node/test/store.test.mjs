// npm test   (after `npm run build`)
import { test, after } from 'node:test'
import assert from 'node:assert/strict'
import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import readline from 'node:readline'
import { Readable } from 'node:stream'
import { pipeline } from 'node:stream/promises'
import { Store, upgrade } from '../index.js'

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

// User review F1: an app keeps the first N characters of an answer, and the cut falls inside an emoji. Before, the
// whole call was refused ("expected an array of span objects: unexpected end of hex escape"). Now the half is U+FFFD,
// as a protobuf encoder makes it, and every span of the call is stored.
test('a text cut inside an emoji (half of a UTF-16 surrogate pair) is stored as U+FFFD, with the other spans', async () => {
  const s = await Store.open(newDir(), quiet)
  const cut = 'Your parcel is on its way now \u{1F600} thanks'.slice(0, 31)
  assert.equal(cut.at(-1), '\ud83d')
  const many = Array.from({ length: 21 }, (_, i) => ({
    traceId: 'cut', spanId: `s${i}`, kind: 'model_generation', startedAt: i, input: i === 7 ? cut : `ok ${i}`,
    ...(i === 8 && { attributes: { note: 'bad \ud800 text', 'k\udc00': '\ud83d\ude00' } }),
  }))
  assert.equal(await s.write(many), 21)
  await s.commit()
  const got = await s.getTrace('cut')
  assert.equal(got.length, 21)
  assert.equal(got.find((x) => x.spanId === 's7').input, 'Your parcel is on its way now \ufffd')
  assert.deepEqual(got.find((x) => x.spanId === 's8').attributes, { note: 'bad \ufffd text', 'k\ufffd': '\u{1F600}' })
  assert.equal(await s.count({ text: { words: 'parcel' } }), 1)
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

test('packAfterMs turns the tight pack on; without it a store has no folder of packs', async () => {
  const [off, on] = [newDir(), newDir()]
  const span = { traceId: 'a', spanId: 'r', kind: 'agent_run', startedAt: Date.now(), input: 'a made-up question', output: 'a made-up answer' }
  for (const [dir, opts] of [[off, quiet], [on, { ...quiet, packAfterMs: 7 * 24 * 3_600_000 }]]) {
    const s = await Store.open(dir, opts)
    await s.write([span])
    await s.commit()
    assert.equal((await s.getSpan({ traceId: 'a', spanId: 'r' })).input, 'a made-up question')
    await s.close()
  }
  // Off: nothing of the packs is in the folder. (On: a span of now is not old enough, so no pack is made here.)
  assert.equal(fs.existsSync(path.join(off, 'packs')), false)
  await assert.rejects(Store.open(newDir(), { packAfterMs: -1 }), /invalid value: integer `-1`/)
  // The engine refuses 0, so this fails when the package does not give the option to the engine.
  const zero = newDir()
  await assert.rejects(Store.open(zero, { packAfterMs: 0 }), /the tight pack: .* must be more than 0/)
})

test('deleteTraces removes whole traces by user, session, ids and filter; purgeDeleted takes the bytes off the disk', async () => {
  const dir = newDir()
  const s = await Store.open(dir, { ...quiet, compression: 'lz4' })
  const secret = 'qzjxkvwpyhgfdmtbnrslcaeiouxqpwzmkjvhgfbdy'
  await s.write(spans())
  await s.write([{ traceId: 't2', spanId: 'x2', parentSpanId: 'r2', kind: 'tool_call', userId: 'u1', startedAt: 2200, input: secret }])
  await s.write([{ traceId: 't4', spanId: 'r4', kind: 'agent_run', userId: 'u3', startedAt: 4000, input: 'this one stays' }])
  await s.writeScores([{ traceId: 't1', name: 'q', value: 1, at: 1 }, { traceId: 't2', name: 'q', value: 1, at: 1 }, { traceId: 'ghost', name: 'q', value: 1, at: 1 }])
  // No commit before it: the delete commits. u1 has t1 and t3, and one span in t2 (of u2): all three go whole.
  const r = await s.deleteUser('u1')
  assert.deepEqual([r.tracesDeleted, r.spansDeleted, r.scoresDeleted, r.segmentsTouched], [3, 8, 2, 1])
  assert.ok(r.segmentsWithDeleted >= 1)
  assert.deepEqual([await s.spanCount(), await s.traceCount(), await s.count({ userId: 'u1' }), await s.count({ userId: 'u2' }), await s.count({ text: { words: secret } })], [1, 1, 0, 0, 0])
  assert.deepEqual([await s.getTrace('t1'), await s.getScores('t2'), (await s.findSessions({})).count, (await s.aggregate({})).map((x) => x.count)], [[], [], 0, [1]])
  // The text is hidden but still in a file, until the purge.
  const holds = (f) => {
    try { return fs.statSync(f).isFile() && fs.readFileSync(f).includes(secret) } catch { return false } // a file that a merge just removed
  }
  const inFiles = () => fs.readdirSync(dir, { recursive: true }).some((f) => holds(path.join(dir, f)))
  assert.equal(inFiles(), true)
  const p = await s.purgeDeleted()
  assert.deepEqual([p.segmentsWithDeleted, p.docsRemoved >= 8, p.bytesBefore > 0 && p.bytesAfter > 0], [0, true, true])
  assert.equal(inFiles(), false)
  assert.equal(await s.count({ text: { words: 'stays' } }), 1)
  // A span that comes after the delete stays. Then the other three ways to name traces.
  await s.write(spans())
  assert.deepEqual(await s.deleteSession('s1').then((x) => [x.tracesDeleted, x.spansDeleted]), [1, 3])
  assert.deepEqual(await s.deleteTraces({ traceIds: ['t2', 'ghost', 'nope'] }).then((x) => [x.tracesDeleted, x.spansDeleted, x.scoresDeleted]), [1, 2, 1])
  assert.deepEqual(await s.deleteTraces({ filter: { or: [{ hasError: true }, { anySpan: [{ text: { words: 'lookup' } }] }] } }).then((x) => [x.tracesDeleted, x.spansDeleted]), [1, 2])
  assert.deepEqual([await s.spanCount(), await s.traceCount()], [1, 1])
  await assert.rejects(s.deleteTraces({ filter: {} }), /no condition/)
  // A text in one field is for queries: a delete with it is refused.
  for (const field of ['inputText', 'outputText']) {
    await assert.rejects(s.deleteTraces({ filter: { anySpan: [{ [field]: { words: 'stays' } }] } }), new RegExp(field))
    await assert.rejects(s.deleteTraces({ filter: { not: { root: { or: [{ [field]: { words: 'stays' } }] } } } }), new RegExp(field))
  }
  assert.equal(await s.spanCount(), 1)
  for (const none of [{}, { userId: 'u1', sessionId: 's1' }])
    await assert.rejects(s.deleteTraces(none), /deleteTraces: say which traces to delete, with one of the fields userId, sessionId, traceIds or filter/)
  await assert.rejects(s.deleteUser(''), /empty/)
  await assert.rejects(s.deleteTraces({ user: 'u1' }), /deleteTraces: unknown variant `user`/)
  await assert.rejects(s.deleteTraces({ filter: { usrId: 'u1' } }), /unknown field `usrId`/)
  await s.close()
  const ro = await Store.open(dir, { readOnly: true })
  await assert.rejects(ro.deleteUser('u1'), /read-only/)
  await assert.rejects(ro.purgeDeleted(), /read-only/)
  await ro.close()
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

test('traceSpans: the spans of a trace without their text, by pages; getSpan: one span', async () => {
  const s = await filled()
  const light = [
    { spanId: 'r1', parentSpanId: null, name: 'chat', kind: 'agent_run', model: null, startedAt: 1000, endedAt: 5000, hasError: false, inputTokens: 0, outputTokens: 0, cost: null },
    { spanId: 'm1', parentSpanId: 'r1', name: '', kind: 'model_generation', model: 'gpt-x', startedAt: 1100, endedAt: 1600, hasError: false, inputTokens: 100, outputTokens: 50, cost: 0.0015 },
    { spanId: 'tl1', parentSpanId: 'r1', name: 'lookup', kind: 'tool_call', model: null, startedAt: 1700, endedAt: 1900, hasError: true, inputTokens: 0, outputTokens: 0, cost: null },
  ]
  assert.deepEqual(await s.traceSpans({ traceId: 't1' }), { count: 3, spans: light, nextCursor: null })
  const page1 = await s.traceSpans({ traceId: 't1', limit: 2 })
  assert.deepEqual([page1.count, page1.spans, typeof page1.nextCursor], [3, light.slice(0, 2), 'string'])
  assert.deepEqual(await s.traceSpans({ traceId: 't1', limit: 2, cursor: page1.nextCursor }), { count: 3, spans: light.slice(2), nextCursor: null })
  assert.deepEqual(await s.traceSpans({ traceId: 't1', limit: 0 }), { count: 3, spans: [], nextCursor: null })
  assert.deepEqual(await s.traceSpans({ traceId: 'nope' }), { count: 0, spans: [], nextCursor: null })
  await assert.rejects(s.traceSpans({}), /traceId/)
  await assert.rejects(s.traceSpans({ traceId: 't1', sort: 'newest' }), /unknown field/)
  await assert.rejects(s.traceSpans({ traceId: 't1', cursor: (await s.searchPage({ limit: 1 })).nextCursor }), /cursor is from the list of spans/)

  // One span with its text, without the trace.
  const t1 = await s.getTrace('t1')
  assert.deepEqual(await s.getSpan({ traceId: 't1', spanId: 'tl1' }), t1[2])
  assert.equal(await s.getSpan({ traceId: 't1', spanId: 'r2' }), null)
  assert.equal(await s.getSpan({ traceId: 'nope', spanId: 'r1' }), null)
  await assert.rejects(s.getSpan('t1'), /invalid type/)
  await assert.rejects(s.getSpan({ traceId: 't1' }), /spanId/)

  // A trace of 5,000 spans in pages of 1,000: every row once, in the order of getTrace, and no text in a row.
  const big = Array.from({ length: 5000 }, (_, i) => ({ traceId: 'big', spanId: `s${String(i).padStart(4, '0')}`, parentSpanId: i ? `s${String((i - 1) >> 2).padStart(4, '0')}` : null,
    kind: 'tool_call', startedAt: 10_000 + (i >> 1), input: `input ${i} `.repeat(50) }))
  for (let i = 0; i < big.length; i += 500) { await s.upsert(big.slice(i, i + 500)); await s.commit() }
  const rows = []
  let pages = 0
  for (let cursor = null; ;) {
    const p = await s.traceSpans({ traceId: 'big', limit: 1000, cursor })
    assert.equal(p.count, 5000)
    rows.push(...p.spans)
    pages++
    if ((cursor = p.nextCursor) === null) break
  }
  assert.equal(pages, 5)
  assert.deepEqual(rows.map((r) => [r.spanId, r.parentSpanId, r.startedAt]), big.map((x) => [x.spanId, x.parentSpanId, x.startedAt]))
  assert.ok(rows.every((r) => !('input' in r) && !('output' in r) && !('attributes' in r)))
  assert.equal((await s.getSpan({ traceId: 'big', spanId: 's4999' })).input, big[4999].input)
  await s.close()
})

// Text with every character that a line reader can take as a line end, and scripts with and without spaces.
const nasty = 'one\ntwo\r\nnel\u0085ls\u{2028}ps\u{2029} "q" back\\slash 日本語 ภาษาไทย 🙂'

async function text(chunks) {
  let out = ''
  let n = 0
  for await (const chunk of chunks) {
    assert.ok(typeof chunk === 'string' && chunk.endsWith('\n'), 'a chunk is whole lines')
    out += chunk
    n++
  }
  return { out, chunks: n }
}

test('diffTraces: two runs lined up, the first difference, and a missing trace', async () => {
  const s = await filled()
  const d = await s.diffTraces({ a: 't1', b: 't2', previewChars: 6 })
  // t1: the agent, a model call, a failed lookup; t2: the agent and a model call. The first difference: the top
  // pair (another name and input); the lookup is only in A.
  // The two roots got other inputs (sameInput false): the name of the top pair is what the runs did, so it still comes first.
  assert.equal(d.sameInput, false)
  assert.deepEqual(d.counts, { same: 0, changed: 2, onlyA: 1, onlyB: 0 })
  assert.deepEqual(d.alignment.map(r => [r.a, r.b, r.change]), [[0, 0, 'changed'], [1, 1, 'changed'], [2, null, 'onlyA']])
  assert.deepEqual(d.alignment[1].differs, ['model', 'input', 'output', 'tokens', 'cost'])
  const f = d.firstDifference
  assert.deepEqual([f.row, f.at, f.differs], [0, 'start', ['name', 'input', 'output', 'duration']])
  assert.equal(f.summary, 'A[0] and B[0], agent_run "chat" / agent_run: name "chat" in A, "" in B; another input; another output; time 4000 ms in A, 1000 ms in B (0.25x)')
  assert.deepEqual(d.a.steps[2], { index: 2, spanId: 'tl1', parentSpanId: 'r1', depth: 1, name: 'lookup', kind: 'tool_call', startedAt: 1700,
    offsetMs: 700, endedAt: 1900, durationMs: 200, hasError: true, errorPreview: 'timeou', errorCut: true, inputPreview: 'lookup', inputChars: 12, inputCut: true,
    outputPreview: '', outputChars: 0 })
  assert.deepEqual([d.a.errors, d.a.inputTokens, d.a.cost, d.b.stepCount, d.b.truncated], [1, 100, 0.0015, 2, false])
  assert.equal((await s.diffTraces({ a: 't1', b: 't1' })).firstDifference, null)
  await assert.rejects(s.diffTraces({ a: 't1', b: 'nope' }), /diff: trace b not found/)
  await assert.rejects(s.diffTraces({ a: 't1' }), /missing field `b`/)
  await assert.rejects(s.diffTraces({ a: 't1', b: 't2', maxSteps: 0 }), /diff: maxSteps must be from 1 to 2000/)
  await s.close()
})

test('export: JSON lines in chunks, one span per line, and the lines load back with write', async () => {
  const s = await Store.open(newDir(), quiet)
  const all = Array.from({ length: 3000 }, (_, i) => ({
    traceId: `t${i % 40}`, spanId: `s${i}`, parentSpanId: i % 40 === i ? null : `s${i % 40}`, kind: i % 3 ? 'tool_call' : 'model_generation',
    userId: `u${i % 7}`, sessionId: `c${i % 11}`, startedAt: 1000 + ((i * 7919) % 3000), endedAt: i % 5 ? 5000 + i : null,
    inputTokens: i, cost: i % 3 ? null : i / 1e6, input: `${nasty} ${i}`, output: i % 2 ? `answer ${i}` : '', attributes: { [`k\u{2028}${i % 2}`]: nasty, n: i },
  }))
  for (let i = 0; i < all.length; i += 600) { await s.write(all.slice(i, i + 600)); await s.commit() }
  await s.writeScores([{ traceId: 't1', name: 'quality', value: 0.5, comment: nasty, at: 7 }, { traceId: 't2', spanId: 's2', name: 'quality', value: 1, source: 'human', at: 9 }])
  await s.commit()

  const { out, chunks } = await text(s.export())
  assert.ok(chunks > 1, `${chunks} chunks`)
  const lines = out.split('\n')
  assert.equal(lines.pop(), '')
  assert.equal(lines.length, 3000)
  // One span per line for every line reader: the same count when every kind of line end splits.
  assert.equal(out.split(/\r\n|[\n\r\u0085\u{2028}\u{2029}]/u).filter(Boolean).length, 3000)
  const spans = lines.map((l) => JSON.parse(l))
  assert.ok(spans.every((x, i) => i === 0 || spans[i - 1].startedAt <= x.startedAt), 'oldest first')
  assert.deepEqual(spans.find((x) => x.spanId === 's7'), (await s.getTrace('t7')).find((x) => x.spanId === 's7'))

  // A filter with a time range; no match is no chunk at all.
  const part = (await text(s.export({ filter: { kind: 'tool_call', from: 1000, to: 2000 } }))).out.split('\n').filter(Boolean).map((l) => JSON.parse(l))
  assert.equal(part.length, await s.count({ kind: 'tool_call', from: 1000, to: 2000 }))
  assert.ok(part.length > 0 && part.every((x) => x.kind === 'tool_call' && x.startedAt >= 1000 && x.startedAt < 2000))
  assert.deepEqual(await text(s.export({ filter: { userId: 'nobody' } })), { out: '', chunks: 0 })
  assert.equal((await text(s.export({ filter: null }))).out, out)

  // Scores have their own export; with a time range on `at`.
  const scores = (await text(s.exportScores())).out.split('\n').filter(Boolean).map((l) => JSON.parse(l))
  assert.deepEqual(scores.map((x) => x.at).sort(), [7, 9])
  assert.equal(scores.find((x) => x.at === 7).comment, nasty)
  assert.equal((await text(s.exportScores({ from: 8 }))).out.split('\n').filter(Boolean).length, 1)

  // The lines load back: a second store gives the same answers.
  const s2 = await Store.open(newDir(), quiet)
  assert.equal(await s2.write(spans), 3000)
  assert.equal(await s2.writeScores(scores), 2)
  await s2.commit()
  for (const t of ['t0', 't7', 't39']) {
    assert.deepEqual(await s2.getTrace(t), await s.getTrace(t))
    assert.deepEqual(await s2.getScores(t), await s.getScores(t))
    assert.deepEqual(await s2.traceSpans({ traceId: t, limit: 100 }), await s.traceSpans({ traceId: t, limit: 100 }))
  }
  const agg = { groupBy: { field: 'userId' }, metrics: ['inputTokens', 'costNanos', 'durationMs'], percentiles: [{ p: 50 }] }
  assert.deepEqual(await s2.aggregate(agg), await s.aggregate(agg))
  assert.deepEqual(await s2.findTraces({ limit: 100, sort: 'oldest', previewChars: 20 }), await s.findTraces({ limit: 100, sort: 'oldest', previewChars: 20 }))
  assert.deepEqual(await s2.findSessions({ limit: 100 }), await s.findSessions({ limit: 100 }))
  assert.equal(await s2.count({ text: { words: 'ภาษาไทย' } }), 3000)
  await s2.close()

  // Through a file, read back line by line with readline (which also ends a line at U+2028 and U+2029).
  const file = path.join(root, 'export.ndjson')
  await pipeline(Readable.from(s.export()), fs.createWriteStream(file))
  let fromFile = 0
  for await (const line of readline.createInterface({ input: fs.createReadStream(file), crlfDelay: Infinity })) {
    assert.equal(JSON.parse(line).input.startsWith(nasty), true)
    fromFile++
  }
  assert.equal(fromFile, 3000)

  // One commit: an export that has started does not see a later delete; one that starts after it does.
  const it = s.export()
  let rest = (await it.next()).value
  await s.deleteTrace('t0')
  await s.commit()
  for await (const chunk of it) rest += chunk
  assert.equal(rest, out)
  assert.equal((await text(s.export())).out.split('\n').length - 1, 3000 - 75)

  // A loop that is left early gives the export up; a bad query is rejected when the loop starts.
  for await (const chunk of s.export()) { assert.ok(chunk.length > 0); break }
  await assert.rejects(s.export({ filter: { nope: 1 } }).next(), /unknown field/)
  await assert.rejects(s.export({ limit: 3 }).next(), /unknown field/)
  await assert.rejects(s.exportScores({ traceId: 't1' }).next(), /unknown field/)
  // An export that is open goes on with its commit after the store is closed; a new one is rejected.
  const open = s.export()
  let tail = (await open.next()).value
  await s.close()
  for await (const chunk of open) tail += chunk
  assert.equal(tail.split('\n').length - 1, 3000 - 75)
  await assert.rejects(s.export().next(), /closed/)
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
  const z = await Store.open(newDir(), { ...quiet, compression: { zstd: 1 }, docstoreBlockBytes: 1 << 20, clusterByTrace: true, maxQueuedBytes: 1 << 20,
    writerHeapBytes: 64 << 20, finalSegmentBytes: 1 << 20, traceCacheSpans: 10, loadMemoryBytes: 0, pieces: true })
  await z.write(spans())
  await z.commit()
  assert.equal(await z.count({ text: { words: 'refund' } }), 5)
  await z.close()
})

test('options: a repeated text is kept once by default, and `pieces: false` writes every text whole', async () => {
  const input = Array.from({ length: 1200 }, (_, i) => `word${(i * 7919) % 5000}`).join(' ')
  for (const [options, kept] of [[{}, true], [{ pieces: true }, true], [{ pieces: false }, false]]) {
    const dir = newDir()
    const s = await Store.open(dir, { ...quiet, ...options })
    await s.write([1, 2, 3].map((i) => ({ traceId: 't', spanId: `s${i}`, kind: 'k', startedAt: i, input })))
    await s.commit()
    assert.deepEqual((await s.getTrace('t')).map((x) => x.input), [input, input, input])
    await s.close()
    // The commit of a store holds the number of its next piece: 0 when every text is whole.
    const { payload } = JSON.parse(fs.readFileSync(path.join(dir, 'meta.json'), 'utf8'))
    assert.equal(JSON.parse(payload).next_piece > 0, kept, JSON.stringify(options))
  }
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
    [() => Store.open(newDir(), { packAfter: 1000 }), /unknown field `packAfter`/], // no public option makes a pack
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

test('usage fields, error text, and a price table: the cost is computed at write time and stored', async () => {
  // Made-up prices, dollars per million tokens.
  const prices = { perMillionTokens: { 'made-up-large': { input: 3, output: 15, cacheRead: 0.3, cacheWrite: 3.75 } } }
  const s = await Store.open(newDir(), { ...quiet, prices })
  await s.write([
    { traceId: 't', spanId: 'a', kind: 'model_generation', model: 'made-up-large', sessionId: 's', startedAt: 100,
      inputTokens: 1000, cacheReadTokens: 600, cacheWriteTokens: 100, outputTokens: 200, reasoningTokens: 64, timeToFirstTokenMs: 400 },
    { traceId: 't', spanId: 'b', kind: 'model_generation', model: 'made-up-large', startedAt: 200, inputTokens: 10, outputTokens: 10, cost: 0.5 },
    { traceId: 't', spanId: 'c', kind: 'model_generation', model: 'other', startedAt: 300, inputTokens: 10, outputTokens: 10,
      status: 'error', error: 'TimeoutError: timed out' },
  ])
  await s.commit()
  // In the table and no cost given: 300 x 3 + 600 x 0.3 + 100 x 3.75 and 200 x 15 dollars per million tokens.
  const a = await s.getSpan({ traceId: 't', spanId: 'a' })
  assert.deepEqual([a.inputCost, a.outputCost, a.cost, a.costComputed, a.cacheReadTokens, a.timeToFirstTokenMs], [0.001455, 0.003, 0.004455, true, 600, 400])
  // A given cost wins; fields that are 0 or not set are left out. A model that is not in the table has no cost.
  const b = await s.getSpan({ traceId: 't', spanId: 'b' })
  assert.deepEqual([b.cost, 'inputCost' in b, 'costComputed' in b, 'cacheReadTokens' in b], [0.5, false, false, false])
  assert.equal((await s.getSpan({ traceId: 't', spanId: 'c' })).cost, null)
  // The parts are inside the totals, never added to them.
  const [t] = (await s.findTraces({})).traces
  assert.deepEqual(
    [t.inputTokens, t.cacheReadTokens, t.cacheWriteTokens, t.reasoningTokens, t.inputCostNanos, t.outputCostNanos, t.costNanos, t.timeToFirstTokenMs],
    [1020, 600, 100, 64, 1455000, 3000000, 504455000, 400])
  const session = (await s.getSession('s')).session
  assert.deepEqual([session.cacheReadTokens, session.reasoningTokens, session.inputCostNanos], [600, 64, 1455000])
  assert.deepEqual(
    await s.aggregate({ metrics: ['totalTokens', 'cacheReadTokens', 'inputCostNanos'], percentiles: [{ p: 50, of: 'timeToFirstTokenMs' }] }),
    [{ key: null, count: 3, sums: [1240, 600, 1455000], percentiles: [400] }])
  // errorText looks in the error message, text does not.
  assert.equal(await s.count({ errorText: { words: 'timed out' } }), 1)
  assert.equal(await s.count({ text: { words: 'timed' } }), 0)
  await assert.rejects(s.write([{ traceId: 't', spanId: 'x', kind: 'k', startedAt: 1, inputTokens: 1, cacheReadTokens: 2 }]), /input_tokens counts every input token/)
  await s.close()
  await assert.rejects(Store.open(newDir(), { ...quiet, prices: { perMillionTokens: { m: { input: 1 } } } }), /output/)
})

test('a mask policy: private data is replaced before it is stored, and counted', async () => {
  // Made-up values. The card number is a public test number.
  const mask = {
    rules: [{ builtin: 'email' }, { builtin: 'credit_card', replace: '<card>' }, { name: 'order', pattern: 'ORD-[0-9]{8}' }],
    dropAttributes: ['user.address'],
  }
  const dir = newDir()
  const s = await Store.open(dir, { durability: 'os', commitInterval: null, mask })
  assert.deepEqual(await s.maskCounts(), { rules: [{ name: 'email', masked: 0 }, { name: 'credit_card', masked: 0 }, { name: 'order', masked: 0 }], droppedAttributes: 0 })
  await s.write([{ traceId: 't', spanId: 'a', kind: 'agent_run', name: 'qzxjvw@example.com', userId: 'qzxjvw@example.com', sessionId: 's', startedAt: 100,
    input: 'Mail qzxjvw@example.com about ORD-20261201', output: 'card 4111 1111 1111 1111', error: 'no mail to qzxjvw@example.com',
    attributes: { user: { address: { street: '12 Qzxjvw Lane' }, contact: ['qzxjvw@example.com'] }, n: 4111111111111111 },
    events: [{ name: 'exception', message: 'qzxjvw@example.com' }] }])
  await s.upsert([{ traceId: 't', spanId: 'b', parentSpanId: 'a', kind: 'tool_call', startedAt: 200, input: 'second qzxjvw@example.com' }])
  await s.writeScores([{ traceId: 't', name: 'quality', value: 1, comment: 'from qzxjvw@example.com', at: 300 }])
  // Before the commit: the write log is on disk, and no file of the store holds the address.
  const files = (d) => fs.readdirSync(d, { withFileTypes: true }).flatMap((e) => e.isDirectory() ? files(path.join(d, e.name)) : [path.join(d, e.name)])
  // (A temporary file of the index can go between the listing and the read: it is skipped.)
  const bytes = (f) => { try { return fs.readFileSync(f) } catch { return Buffer.alloc(0) } }
  const data = files(dir).map((f) => [f, bytes(f)])
  assert.ok(data.some(([f, b]) => f.endsWith('.log') && b.includes('[EMAIL]')), 'the write log holds the masked spans')
  // The span name and the user id are not masked (and they are in the log): only the masked places count here.
  for (const secret of ['Mail qzxjvw', 'ORD-2026', 'Qzxjvw Lane', '4111 1111']) {
    assert.ok(!data.some(([, b]) => b.includes(secret)), secret)
  }
  await s.commit()
  // No search finds it in a masked place; the replacement is found.
  for (const text of [{ words: 'qzxjvw' }, { contains: 'xjv' }, { prefix: 'qzx' }, { phrase: 'ORD-20261201' }, { contains: '1111' }]) {
    assert.equal(await s.count({ text }), 0, JSON.stringify(text))
    for (const field of ['inputText', 'outputText', 'errorText']) assert.equal(await s.count({ [field]: text }), 0, field)
  }
  assert.equal(await s.count({ attributes: { 'user.contact': 'qzxjvw@example.com' } }), 0)
  assert.equal(await s.count({ attributes: { 'user.contact': '[EMAIL]' } }), 1)
  assert.equal(await s.count({ text: { words: 'EMAIL' } }), 2)
  const a = await s.getSpan({ traceId: 't', spanId: 'a' })
  assert.deepEqual([a.input, a.output, a.error], ['Mail [EMAIL] about [ORDER]', 'card <card>', 'no mail to [EMAIL]'])
  assert.deepEqual(a.attributes, { user: { contact: ['[EMAIL]'] }, n: 4111111111111111 })
  assert.deepEqual(a.events, [{ name: 'exception', message: '[EMAIL]' }])
  // Not masked: ids and the span name.
  assert.deepEqual([a.name, a.userId], ['qzxjvw@example.com', 'qzxjvw@example.com'])
  assert.equal((await s.getSpan({ traceId: 't', spanId: 'b' })).input, 'second [EMAIL]')
  assert.equal((await s.getScores('t'))[0].comment, 'from [EMAIL]')
  const [t] = (await s.findTraces({ previewChars: 100 })).traces
  assert.deepEqual([t.inputPreview, t.outputPreview], ['Mail [EMAIL] about [ORDER]', 'card <card>'])
  assert.equal((await s.findSessions({})).sessions[0].firstInput, 'Mail [EMAIL] about [ORDER]')
  let lines = ''
  for await (const chunk of s.export({})) lines += chunk
  for await (const chunk of s.exportScores({})) lines += chunk
  assert.ok(!lines.includes('Mail qzxjvw') && !lines.includes('4111 1111') && !lines.includes('Lane') && lines.includes('from [EMAIL]'))
  assert.deepEqual(await s.maskCounts(), { rules: [{ name: 'email', masked: 6 }, { name: 'credit_card', masked: 1 }, { name: 'order', masked: 1 }], droppedAttributes: 1 })
  await s.close()
  // No policy: no counts. A wrong rule rejects the open.
  const plain = await Store.open(newDir(), quiet)
  assert.equal(await plain.maskCounts(), null)
  await plain.close()
  await assert.rejects(Store.open(newDir(), { ...quiet, mask: { rules: [{ builtin: 'person_name' }] } }), /invalid mask policy: rule 1 .*no built-in rule/)
  await assert.rejects(Store.open(newDir(), { ...quiet, mask: { rules: [{ name: 'x', pattern: '(' }] } }), /invalid mask policy: rule 1 \("x"\): pattern/)
  await assert.rejects(Store.open(newDir(), { ...quiet, mask: { rules: [{ builtin: 'email', action: 'hash' }] } }), /unknown field `action`/)
})

// The upgrade in place (ANU-118). This package has no older format to upgrade from, so a store of its own format
// is what the calls can be shown on: nothing to do, and nothing changed. (A real upgrade: the tests of the engine
// and of the server in the build with the test format.)
test('upgrade: a store of this format needs nothing', async () => {
  const dir = newDir()
  const s = await Store.open(dir, { ...quiet, upgrade: 'auto' })
  await s.write([{ traceId: 't', spanId: 'a', kind: 'llm_call', startedAt: 1000 }])
  // The check only reads: it runs while the store is open for writing.
  const open = await upgrade.check(dir)
  assert.deepEqual([open.needed, open.kind, open.from, open.to, open.oldCopyBytes, open.leftovers], [false, 'none', open.to, open.to, 0, []])
  // The other calls take the writer lock: refused while the store is open.
  await assert.rejects(upgrade.run(dir), /another writer/)
  await s.close()
  const files = () => fs.readdirSync(dir, { recursive: true }).sort().join('\n')
  const before = files()
  const run = await upgrade.run(dir, quiet)
  assert.deepEqual([run.kind, run.from, run.to, run.generation], ['none', open.to, open.to, 1])
  assert.deepEqual([(await upgrade.finalize(dir)).oldCopyBytes, (await upgrade.check(dir)).needed], [0, false])
  await assert.rejects(upgrade.undo(dir), /no upgrade to undo/)
  await assert.rejects(upgrade.undo(dir, { loseWrites: true }), /no upgrade to undo/)
  assert.equal(files(), before)
  await assert.rejects(upgrade.check(newDir()), /no store at/)
  await assert.rejects(upgrade.check(42), /path must be a string/)
  await assert.rejects(Store.open(newDir(), { ...quiet, upgrade: 'always' }), /unknown variant `always`/)
  const again = await Store.open(dir, { ...quiet, upgrade: 'never' })
  assert.equal(await again.count({}), 1)
  await again.close()
})

// An upgrade of another process moves the store to a new folder in its folder, in one step: the record `store.json`
// then names it. Made by hand here, because this package has no older format. A store that is open read-only says so in
// every read, also in the counts, and does not go on with the old numbers.
test('upgrade: a read-only store says that the store moved, also in its counts', async () => {
  const dir = newDir()
  const s = await Store.open(dir, quiet)
  await s.write([{ traceId: 't', spanId: 'a', kind: 'llm_call', startedAt: 1000 }])
  await s.close()
  const r = await Store.open(dir, { ...quiet, readOnly: true })
  assert.deepEqual([await r.spanCount(), await r.traceCount()], [1, 1])
  const gen = path.join(dir, 'gen-0000000002')
  fs.mkdirSync(gen)
  for (const f of fs.readdirSync(dir)) {
    if (f !== 'store.json' && !f.endsWith('.lock') && !f.startsWith('gen-')) fs.cpSync(path.join(dir, f), path.join(gen, f), { recursive: true })
  }
  const record = JSON.parse(fs.readFileSync(path.join(dir, 'store.json'), 'utf8'))
  fs.writeFileSync(path.join(dir, 'new-record'), JSON.stringify({ ...record, generation: 2 }))
  fs.renameSync(path.join(dir, 'new-record'), path.join(dir, 'store.json'))
  await new Promise((ok) => setTimeout(ok, 100)) // a read asks the record at most every 50 ms
  for (const read of [() => r.spanCount(), () => r.traceCount(), () => r.segmentCount(), () => r.count({})]) {
    await assert.rejects(read(), /the store moved to another generation: open it again/)
  }
  await r.close()
  const again = await Store.open(dir, { ...quiet, readOnly: true })
  assert.deepEqual([await again.spanCount(), await again.traceCount()], [1, 1])
  await again.close()
})

// 12 runs that fail at the tool refund, all paid with a gift card; 12 good ones, paid with a visa card.
function refunds() {
  const spans = []
  for (let i = 0; i < 24; i++) {
    const failed = i % 2 === 0
    const t = `w${i}`, at = 1000 + i * 1000
    spans.push(
      { traceId: t, spanId: `r${i}`, name: 'support', kind: 'agent_run', startedAt: at, endedAt: at + 900 },
      { traceId: t, spanId: `o${i}`, parentSpanId: `r${i}`, name: 'order', kind: 'tool_call', startedAt: at + 100, endedAt: at + 200,
        output: `order ${i} was paid with a ${failed ? 'gift' : 'visa'} card` },
      { traceId: t, spanId: `f${i}`, parentSpanId: `r${i}`, name: 'refund', kind: 'tool_call', startedAt: at + 300, endedAt: at + 400,
        ...(failed ? { status: 'error', error: 'no card to pay back to' } : { output: 'done' }) },
    )
  }
  return spans
}

test('whyTraces: what the failed runs have before they fail, groups by ids, and wrong questions', async () => {
  const s = await Store.open(newDir(), quiet)
  await s.write(refunds())
  await s.commit()
  const w = await s.whyTraces({ a: { filter: { hasError: true } } })
  assert.equal(w.compared, 'beforeFailure')
  assert.deepEqual([w.a.runs, w.a.failed, w.b.runs, w.b.failed], [12, 12, 12, 0])
  assert.equal(w.facts.length, 1)
  const [f] = w.facts
  assert.deepEqual([f.a, f.b], [{ with: 12, of: 12 }, { with: 0, of: 12 }])
  assert.match(f.fact, /gift/)
  assert.equal(f.parts[0].tool, 'order')
  // The examples are runs of the failed group, with the step that has it.
  for (const e of f.examples) assert.match((await s.getSpan({ traceId: e.traceId, spanId: e.spanId })).output, /gift/)
  // The error itself is in a list of its own.
  assert.ok(w.errors.length > 0 && w.errors.every((e) => e.a.with === 12 && e.b.with === 0))
  // Groups that differ in nothing.
  const ids = (n) => Array.from({ length: 12 }, (_, i) => `w${2 * i + (i < 6 ? n : 1 - n)}`)
  const same = await s.whyTraces({ a: { traceIds: ids(0) }, b: { traceIds: ids(1) }, compare: 'whole' })
  assert.deepEqual([same.facts, same.errors, same.nothingElse, same.notLookedAt], [[], [], true, []])
  await assert.rejects(s.whyTraces({ a: {} }), /why: the group a has no condition/)
  await assert.rejects(s.whyTraces({}), /missing field `a`/)
  await assert.rejects(s.whyTraces({ a: { filter: { hasError: true } }, limit: 0 }), /why: limit must be 1 to 20/)
  await s.close()
})
