// node big.mjs make <package> <store> <writes.jsonl> <rounds>: the writes of gen.py again and again, with new ids and later times in each round.
// node big.mjs hash <package> <store> <options JSON>: the count and one hash of every exported span and score, whatever their order.
import { readFileSync } from 'node:fs'
import { createHash } from 'node:crypto'
import { createRequire } from 'node:module'
const [what, pkg, dir, a, b] = process.argv.slice(2)
const { Store } = createRequire(pkg + '/package.json')(pkg)
if (what === 'make') {
  const calls = readFileSync(a, 'utf8').split('\n').filter(Boolean).map((l) => JSON.parse(l))
  const st = await Store.open(dir, { durability: 'os' })
  let spans = 0
  for (let k = 0; k < Number(b); k++) {
    const id = (s) => k === 0 || s === undefined ? s : createHash('md5').update(`${k}-${s}`).digest('hex').slice(0, s.length)
    const day = k * 3_600_000 * 5
    for (const { call, arg } of calls) {
      if (call === 'upsert') {
        const l = arg.map((s) => { const n = { ...s, traceId: id(s.traceId), spanId: id(s.spanId), startedAt: s.startedAt + day }; if (s.parentSpanId) n.parentSpanId = id(s.parentSpanId); if (s.endedAt) n.endedAt = s.endedAt + day; if (s.sessionId) n.sessionId = k ? `${s.sessionId}-${k}` : s.sessionId; return n })
        await st.upsert(l); spans += l.length
      } else if (k === 0 || call === 'commit') await st[call](...(arg == null ? [] : [arg]))
    }
  }
  await st.close()
  console.log(JSON.stringify({ spansWritten: spans }))
} else {
  const st = await Store.open(dir, JSON.parse(a))
  const r = { spanCount: await st.spanCount(), traceCount: await st.traceCount() }
  for (const call of ['export', 'exportScores']) {
    const sum = Buffer.alloc(32); let n = 0
    for await (const c of st[call]({})) for (const l of c.split('\n')) if (l) { n++; const h = createHash('sha256').update(l).digest(); for (let i = 0, carry = 0; i < 32; i++) { carry += sum[i] + h[i]; sum[i] = carry & 255; carry >>= 8 } }
    r[call] = { lines: n, hash: sum.toString('hex').slice(0, 32) }
  }
  console.log(JSON.stringify(r)); await st.close()
}
