// node claims.mjs <folder of the magpiedb package>: the claims with a number in bindings/node/README.md (the same ones in the Python README), on that package.
import { createRequire } from 'node:module'
import fs from 'node:fs'
import path from 'node:path'
import os from 'node:os'
const pkg = path.resolve(process.argv[2]); const { Store } = createRequire(pkg + '/package.json')(pkg)
const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'magpie-claims-')); let bad = 0
const ok = (what, v, more = '') => { if (!v) bad++; console.log(v ? 'true ' : 'FALSE', what, more) }
const err = async f => { try { await f(); return null } catch (e) { return String(e.message) } }
const H = 3600e3, T = 1764000000000 - (1764000000000 % H)
let seed = 7; const rnd = () => (seed = (seed * 1103515245 + 12345) % 2147483648) / 2147483648
const st = await Store.open(tmp + '/s', { commitInterval: null, mask: { rules: [{ builtin: 'email' }, { builtin: 'secret' }] } })
const nest = n => { let v = 1; for (let i = 0; i < n; i++) v = [v]; return v }
const s = (i, x = {}) => ({ traceId: 't' + i, spanId: 's' + i, kind: 'tool_call', name: 'n', startedAt: T + i, endedAt: T + i + 1 + Math.floor(Math.exp(rnd() * 12)), input: 'refund number ' + i, ...x })
await st.write(Array.from({ length: 30000 }, (_, i) => s(i))); await st.commit()
for (const p of [50, 90, 95, 99, 99.9]) {
  const [e] = await st.aggregate({ percentiles: [{ p }] }), [a] = await st.aggregate({ percentiles: [{ p, approx: true }] })
  const off = Math.abs(a.percentiles[0] / e.percentiles[0] - 1); ok(`approx p${p} is at most 1% off`, off <= 0.01, `exact ${e.percentiles[0]}, sketch ${a.percentiles[0]}, ${(off * 100).toFixed(3)}%`)
}
ok('limit: default 50 (search, findTraces)', (await st.search({})).length === 50 && (await st.findTraces({})).traces.length === 50)
// `attributes` itself is one level, and each list one more: 63 lists is 64 levels.
ok('a span of 64 levels is taken', (await err(() => st.write([s(1e6, { attributes: { a: nest(63) } })]))) === null)
const e65 = await err(() => st.write([s(1e6 + 1, { attributes: { a: nest(64) } })])); ok('a span of 65 levels is refused', !!e65, e65)
const f = n => { let v = { kind: 'x' }; for (let i = 0; i < n; i++) v = { not: v }; return v }
let deep = 0; while (deep < 60 && (await err(() => st.count(f(deep + 1)))) === null) deep++; ok('a filter has at most 32 levels', deep === 31 || deep === 32, `the deepest one taken has ${deep} times "not" over the filter`)
const second = await err(() => Store.open(tmp + '/s', {})); ok('a second writer is refused', /another writer/.test(second ?? ''), second)
const ro = await Store.open(tmp + '/s', { readOnly: true }); ok('a read-only open next to the writer is fine', (await ro.count({})) >= 30000); await ro.close()
await st.write([s(2e6, { startedAt: T - 5 * H, endedAt: null, input: 'mail ana.secret@example.com key sk-ant-api03-' + 'Ab3'.repeat(31) + '-AA', inputTokens: Number.MAX_SAFE_INTEGER }), s(2e6 + 1, { inputTokens: 10 })]); await st.commit()
const big = await err(() => st.aggregate({ metrics: ['inputTokens'] })); ok('a sum above 2^53 is an error', !!big, big)
const d = await st.dropBefore(T - 4 * H + 60e3); ok('the cutoff goes down to a whole hour', d.cutoff === T - 4 * H && d.spansDropped === 1, JSON.stringify(d))
await st.write([s(3e6, { input: 'mail ana.secret@example.com now' })]); await st.commit(); await st.close()
let hit = 0; const walk = x => { for (const n of fs.readdirSync(x, { withFileTypes: true })) { const q = path.join(x, n.name); n.isDirectory() ? walk(q) : (hit += fs.readFileSync(q).includes('ana.secret')) } }
walk(tmp); ok('no file holds the text that was masked (plain bytes; compressed blocks are read by the store below)', hit === 0)
const again = await Store.open(tmp + '/s', {}); ok('no search finds it', (await again.count({ text: { words: 'ana.secret@example.com' } })) === 0 && !(await again.getSpan({ traceId: 't3000000', spanId: 's3000000' })).input.includes('ana')); await again.close()
fs.rmSync(tmp, { recursive: true }); console.log(bad ? `${bad} FALSE` : 'all true'); process.exit(bad ? 1 : 0)
