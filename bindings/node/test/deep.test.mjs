// Very deep JSON in a call of the package (ANU-79): an error, and the process answers the next call. Each call
// runs its Rust code on a blocking thread of the tokio runtime of napi-rs (napi 3.16 `create_runtime`: the default
// builder, so 2 MiB of stack, tokio 1.54). A stack overflow there ends the whole Node process: this file then
// fails with a signal, not with a failed assertion. Run it on a release AND on a debug build of the addon
// (`npm run build` / `npm run build:debug`): a debug build needs several times the stack for the same text.
import { test, after } from 'node:test'
import assert from 'node:assert/strict'
import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import { createRequire } from 'node:module'
import { Store } from '../index.js'

const native = createRequire(import.meta.url)('../binding.js')
const root = fs.mkdtempSync(path.join(os.tmpdir(), 'magpie-node-deep-'))
after(() => fs.rmSync(root, { recursive: true, force: true }))
const quiet = JSON.stringify({ durability: 'none', commitInterval: null })

const DEPTHS = [127, 128, 129, 5000, 200000]
const nest = (open, inner, close, n) => open.repeat(n) + inner + close.repeat(n)
const lists = n => nest('[', '0', ']', n)
const leaf = '{"userId":"u"}'
const spanFilters = n => [
  ['not', nest('{"not":', leaf, '}', n)],
  ['and', nest('{"and":[', leaf, ']}', n)],
  ['or', nest('{"or":[', leaf, ']}', n)],
  ['attributes', `{"attributes":{"k":${lists(n)}}}`],
]
const traceFilters = n => [
  ['not', nest('{"not":', leaf, '}', n)],
  ['and', nest('{"and":[', leaf, ']}', n)],
  ['or', nest('{"or":[', leaf, ']}', n)],
  ['anySpan not', `{"anySpan":[${nest('{"not":', leaf, '}', n)}]}`],
  ['root attributes', `{"root":{"attributes":{"k":${lists(n)}}}}`],
]

// Every call that takes a JSON text, with a text n levels deep: [op, what, text].
const OPS = ['write', 'upsert', 'writeScores', 'deleteTrace', 'dropBefore', 'deleteTraces', 'search', 'searchPage', 'count',
  'getTrace', 'getScores', 'getSessionScores', 'aggregateScores', 'traceSpans', 'getSpan', 'findTraces', 'findSessions',
  'getSession', 'aggregate', 'diffTraces', 'whyTraces', 'checkContract', 'verifyContract']
function calls(n) {
  const out = OPS.map(op => [op, 'lists as the argument', lists(n)])
  for (const [kind, f] of spanFilters(n)) {
    out.push(['search', kind, `{"filter":${f}}`], ['searchPage', kind, `{"filter":${f}}`], ['count', kind, f], ['aggregate', kind, `{"filter":${f}}`])
  }
  for (const [kind, f] of traceFilters(n)) {
    out.push(['findTraces', kind, `{"filter":${f}}`], ['whyTraces', kind, `{"a":{"filter":${f}}}`], ['deleteTraces', kind, `{"filter":${f}}`], ['aggregateScores', kind, `{"score":{"name":"q"},"traces":${f}}`])
  }
  for (const op of ['write', 'upsert']) {
    out.push([op, 'attributes', `[{"traceId":"t","spanId":"s","kind":"k","startedAt":1,"attributes":{"k":${lists(n)}}}]`])
    out.push([op, 'events', `[{"traceId":"t","spanId":"s","kind":"k","startedAt":1,"events":[${lists(n)}]}]`])
  }
  out.push(['writeScores', 'a list as the value', `[{"traceId":"t","name":"q","value":${lists(n)},"at":1}]`])
  return out
}

test('a very deep JSON text in any call is an error, and the next call is answered', async () => {
  const s = await native.open(path.join(root, 'calls'), quiet)
  await s.call('write', '[{"traceId":"t","spanId":"s","kind":"k","startedAt":1,"userId":"u"}]')
  await s.call('commit', 'null')
  for (const n of DEPTHS) {
    for (const [op, what, text] of calls(n)) {
      await assert.rejects(s.call(op, text), `${op}, ${what}, ${n} levels: taken`)
      assert.equal(await s.call('spanCount', 'null'), '1', `${op}, ${what}, ${n} levels`)
    }
    for (const [kind, f] of spanFilters(n)) await assert.rejects(s.export('spans', `{"filter":${f}}`), `export spans, ${kind}, ${n} levels`)
    await assert.rejects(s.export('spans', lists(n)), `export spans, lists, ${n} levels`)
    await assert.rejects(s.export('scores', lists(n)), `export scores, lists, ${n} levels`)
    await assert.rejects(native.open(path.join(root, `open-${n}`), lists(n)), `open, lists as the options, ${n} levels`)
    await assert.rejects(native.open(path.join(root, `open-mask-${n}`), `{"mask":{"rules":${lists(n)}}}`), `open, a mask policy, ${n} levels`)
  }
  assert.equal(await s.call('traceCount', 'null'), '1')
  await s.close()
})

test('a very deep value through the Store class is an error, and the next call is answered', async () => {
  const s = await Store.open(path.join(root, 'class'), JSON.parse(quiet))
  for (const n of DEPTHS) {
    let not = { userId: 'u' }
    for (let i = 0; i < n; i++) not = { not: not }
    await assert.rejects(s.findTraces({ filter: not }), `findTraces, ${n} levels of not`)
    let list = 0
    for (let i = 0; i < n; i++) list = [list]
    await assert.rejects(s.write([{ traceId: 't', spanId: 's', kind: 'k', startedAt: 1, attributes: { k: list } }]), `write, ${n} levels`)
    assert.equal(await s.spanCount(), 0)
  }
  await s.close()
})
