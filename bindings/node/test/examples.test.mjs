// The shared JSON examples (testdata/query-examples.json): the server runs the same file and must get the same answers.
import { test, after } from 'node:test'
import assert from 'node:assert/strict'
import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import { Store } from '../index.js'

const file = JSON.parse(fs.readFileSync(new URL('../../../testdata/query-examples.json', import.meta.url), 'utf8'))
const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'magpie-node-examples-'))
after(() => fs.rmSync(dir, { recursive: true, force: true }))

test('testdata/query-examples.json', async (t) => {
  const s = await Store.open(dir, { durability: 'none', commitInterval: null })
  assert.equal(await s.write(file.spans), file.spans.length)
  assert.equal(await s.writeScores(file.scores), file.scores.length)
  await s.commit()
  for (const ex of file.examples) {
    await t.test(ex.name, async () => {
      // write: also commit, so the examples after it see the spans
      const call = ex.call === 'write' ? s.write(ex.arg).then(async (n) => (await s.commit(), n)) : s[ex.call](ex.arg)
      if ('error' in ex) await assert.rejects(call, (e) => e.message.includes(ex.error) || assert.fail(`${e.message} does not contain ${ex.error}`))
      else {
        const got = await call
        // What it cost (time, memory, threads) is another number on each machine.
        if (ex.call === 'whyTraces') delete got.work
        assert.deepEqual(got, ex.answer)
      }
    })
  }
  await s.close()
})
