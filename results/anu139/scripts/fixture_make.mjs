// node fixture_make.mjs <published magpiedb 0.1.0> <data folder of gen.py> <mask.json> <prices.json> <new store>
// The store of the published package that testdata/stores/v0.1.0-killed holds: the first half of the writes with `pieces`
// on and a clean close, the rest with `pieces` off, then 3 writes that no commit holds, and SIGKILL.
import { readFileSync } from 'node:fs'
import { createRequire } from 'node:module'
const [pkg, data, mask, prices, dir] = process.argv.slice(2)
const { Store } = createRequire(pkg + '/package.json')(pkg)
const calls = readFileSync(`${data}/writes.jsonl`, 'utf8').split('\n').filter(Boolean).map((l) => JSON.parse(l))
const opts = { durability: 'disk', commitInterval: null, mask: JSON.parse(readFileSync(mask)), prices: JSON.parse(readFileSync(prices)) }
const run = async (st, list) => { for (const { call, arg } of list) await st[call](...(arg === undefined ? [] : [arg])) }
const half = calls.length >> 1
let st = await Store.open(dir, { ...opts, pieces: true })
await run(st, calls.slice(0, half))
await st.close()
st = await Store.open(dir, opts)
await run(st, calls.slice(half, -1)); await st.commit()
const tail = calls.at(-1).arg
await st.upsert(tail.slice(0, 5)); await st.write(tail.slice(5))
await st.writeScores([{ traceId: tail[0].traceId, name: 'quality', value: 0.5, at: 1764000000000, comment: 'mail to last.writer@example.com' }])
process.kill(process.pid, 'SIGKILL')
