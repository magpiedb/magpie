// node not_fuzz.mjs <package> <seed> <filters>: random filters with `not`, `and`, `or` around phrases, words and time ranges, on a store of made-up spans,
// counted by the store and by a plain loop in JavaScript. Exit 1 on a different count or a different list of spans.
import { createRequire } from 'node:module'
import fs from 'node:fs'; import os from 'node:os'; import path from 'node:path'
const [pkg, seed0, total] = [process.argv[2], +process.argv[3], +process.argv[4]]; const { Store } = createRequire(pkg + '/package.json')(pkg)
let x = seed0 >>> 0; const r = (n) => { x ^= x << 13; x >>>= 0; x ^= x >>> 17; x ^= x << 5; x >>>= 0; return x % n }
const W = 'red blue green kettle lamp refund policy order ticket seat'.split(' '), T = 1764000000000, pick = (a) => a[r(a.length)]
const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'magpie-not-')), st = await Store.open(dir + '/s', { commitInterval: null, durability: 'none' })
const all = []; const N = 6000
for (let i = 0; i < N; i++) {
  // runs of many equal spans and gaps, so that a phrase or a range starts late or ends early in a segment
  const zone = Math.floor(i / 97) % 5, n = 2 + r(7), w = Array.from({ length: n }, () => zone === 0 ? pick(W.slice(0, 3)) : pick(W))
  const s = { traceId: 't' + Math.floor(i / 4), spanId: 's' + i, name: 'n', kind: pick(['tool_call', 'model_generation', 'agent_run']), service: pick(['a', 'b']), startedAt: T + (r(4) ? i * 1000 : r(N) * 1000), input: w.join(' '), model: pick(['m1', 'm2', undefined]) }
  if (!r(6)) s.error = 'timeout'
  all.push(s)
}
for (let i = 0; i < N; ) { const n = 200 + r(1500); await st.write(all.slice(i, i + n)); await st.commit(); i += n }
const leaf = () => { switch (r(6)) {
  case 0: { const a = pick(W), b = pick(W); return [{ text: { phrase: `${a} ${b}` } }, (s) => ` ${s.input} `.includes(` ${a} ${b} `)] }
  case 1: { const a = pick(W); return [{ text: { words: a } }, (s) => s.input.split(' ').includes(a)] }
  case 2: { const f = T + r(N) * 1000; return [{ from: f }, (s) => s.startedAt >= f] }
  case 3: { const t = T + r(N) * 1000; return [{ to: t }, (s) => s.startedAt < t] }
  case 4: { const f = T + r(N) * 1000, t = f + r(N) * 1000; return [{ from: f, to: t }, (s) => s.startedAt >= f && s.startedAt < t] }
  default: { const k = pick([['service', 'a'], ['kind', 'tool_call'], ['model', 'm1'], ['hasError', true], ['traceId', 't' + r(1500)]]); return [{ [k[0]]: k[1] }, k[0] === 'hasError' ? (s) => !!s.error : (s) => s[k[0]] === k[1]] } } }
const make = (d) => { // a filter: some conditions side by side, and `not`, `and`, `or` below them
  let [f, p] = leaf(); f = { ...f }
  for (let i = r(3); i > 0; i--) { const [g, q] = leaf(); if (Object.keys(g).every((k) => !(k in f)) && !('from' in f && 'to' in g) && !('to' in f && 'from' in g)) { Object.assign(f, g); const a = p; p = (s) => a(s) && q(s) } }
  if (d > 0) { const m = r(4); const a = p
    if (m === 0 || m === 1) { const [g, q] = make(d - 1); f.not = g; p = (s) => a(s) && !q(s) }
    if (m === 2) { const l = [make(d - 1), make(d - 1)]; f.or = l.map((y) => y[0]); p = (s) => a(s) && l.some((y) => y[1](s)) }
    if (m === 3) { const [g, q] = make(d - 1), [h, t] = make(d - 1); f.and = [{ not: g }, h]; p = (s) => a(s) && !q(s) && t(s) } }
  return [f, p] }
let bad = 0, some = 0, nots = 0
for (let i = 0; i < total; i++) {
  const [f, p] = make(1 + r(3)); const want = all.filter(p); const c = await st.count(f); if (want.length && want.length < N) some++; if (JSON.stringify(f).includes('"not"')) nots++
  const limit = 30, got = (await st.search({ filter: f, limit })).map((s) => s.spanId), w = new Set(want.map((s) => s.spanId)), top = want.map((s) => s.startedAt).sort((a, b) => b - a).slice(0, limit)
  const listOk = got.length === Math.min(limit, want.length) && got.every((id) => w.has(id)) && new Set(got).size === got.length && got.every((id, k) => all[+id.slice(1)].startedAt === top[k])
  if (c !== want.length || !listOk) { if (bad++ < 5) console.log('WRONG', JSON.stringify(f), 'store', c, 'loop', want.length, 'list ok', listOk) }
}
console.log(JSON.stringify({ seed: seed0, filters: total, withNot: nots, withSomeButNotAllSpans: some, wrong: bad })); await st.close(); fs.rmSync(dir, { recursive: true }); process.exit(bad ? 1 : 0)
