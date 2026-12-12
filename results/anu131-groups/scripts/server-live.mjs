// A live magpie-server with small writes (the gate of ANU-131, point 5): the same work for two binaries in turn.
//   node server-live.mjs <magpie-server> <folder for the store> <label>
// Part 1, 60 s at a fixed rate: 8 senders, 160 requests a second, 20 spans each (OTLP/JSON, about 1 KB of text a span), and
// 20 queries a second next to them. Part 2, 30 s: 8 senders as fast as the server answers. One line of JSON.
import { spawn } from 'node:child_process'
import { createInterface } from 'node:readline'
import { readFileSync, readdirSync, rmSync } from 'node:fs'
import http from 'node:http'

const [bin, dir, label] = process.argv.slice(2)
rmSync(dir, { recursive: true, force: true })
const server = spawn(bin, ['--dir', dir, '--http-addr', '127.0.0.1:0', '--grpc-addr', '127.0.0.1:0', '--durability', 'disk'], { stdio: ['ignore', 'pipe', 'pipe'] })
const port = await new Promise((ok, no) => {
  const see = (l) => { const m = l.match(/http[^0-9]*127\.0\.0\.1:(\d+)/i); if (m) ok(+m[1]) }
  for (const s of [server.stdout, server.stderr]) createInterface({ input: s }).on('line', see)
  server.on('exit', (c) => no(new Error(`the server ended: ${c}`)))
})
const agent = new http.Agent({ keepAlive: true, maxSockets: 64 })
const post = (path, body) => new Promise((ok, no) => {
  const t = performance.now()
  const r = http.request({ host: '127.0.0.1', port, path, method: 'POST', agent, headers: { 'content-type': 'application/json', 'content-length': Buffer.byteLength(body) } }, (res) => {
    let n = 0
    res.on('data', (d) => { n += d.length })
    res.on('end', () => ok({ status: res.statusCode, ms: performance.now() - t, bytes: n }))
  })
  r.on('error', no)
  r.end(body)
})
// The same texts in the same order for both binaries.
let seed = 1
const rnd = (n) => { seed = (Math.imul(seed, 1103515245) + 12345) >>> 0; return (seed >>> 8) % n }
const words = Array.from({ length: 20000 }, (_, i) => `w${(i * 7919 % 100003).toString(36)}`)
const text = () => Array.from({ length: 160 }, () => words[rnd(words.length)]).join(' ')
let made = 0
const t0 = Date.now()
const request = () => {
  const trace = (made + 1).toString(16).padStart(32, '0')
  const spans = Array.from({ length: 20 }, (_, i) => {
    const at = BigInt(t0 + made) * 1000000n
    made++
    return { traceId: trace, spanId: made.toString(16).padStart(16, '0'), ...(i ? { parentSpanId: (made - i).toString(16).padStart(16, '0') } : {}), name: i ? `step ${i}` : 'run', startTimeUnixNano: String(at), endTimeUnixNano: String(at + 5000000n),
      attributes: [{ key: 'gen_ai.operation.name', value: { stringValue: 'chat' } }, { key: 'gen_ai.request.model', value: { stringValue: `m${i % 3}` } }, { key: 'gen_ai.prompt', value: { stringValue: text() } }, { key: 'gen_ai.usage.input_tokens', value: { intValue: '120' } }] }
  })
  return JSON.stringify({ resourceSpans: [{ resource: { attributes: [{ key: 'service.name', value: { stringValue: 'live' } }] }, scopeSpans: [{ spans }] }] })
}
const queries = [
  ['search', '/v1/search', () => ({ filter: { text: { words: `${words[rnd(words.length)]} ${words[rnd(300)]}` } }, limit: 50 })],
  ['find', '/v1/traces/find', () => ({ filter: {}, limit: 50 })],
  ['aggregate', '/v1/aggregate', () => ({ filter: {}, groupBy: { field: 'model' }, metrics: ['inputTokens'] })],
]
const bodies = Array.from({ length: 9600 }, request)
const pct = (list, p) => { const s = [...list].sort((a, b) => a - b); return s.length ? +s[Math.min(s.length - 1, Math.ceil(p / 100 * s.length) - 1)].toFixed(3) : null }
const sum = (list) => ({ n: list.length, p50: pct(list, 50), p95: pct(list, 95), p99: pct(list, 99), max: pct(list, 100) })
const bad = {}
const note = (r, list) => { if (r.status === 200) list.push(r.ms); else bad[r.status] = (bad[r.status] ?? 0) + 1 }

// The seconds of CPU of each kind of thread (Linux), and of the whole process (threads that ended too).
const cpu = () => {
  const of = {}
  const seconds = (f) => { const rest = f.slice(f.lastIndexOf(')') + 2).split(' '); return (+rest[11] + +rest[12]) / 100 }
  try {
    for (const t of readdirSync(`/proc/${server.pid}/task`)) {
      const f = readFileSync(`/proc/${server.pid}/task/${t}/stat`, 'utf8'), s = seconds(f)
      const name = f.slice(f.indexOf('(') + 1, f.lastIndexOf(')'))
      of[name] = { threads: (of[name]?.threads ?? 0) + 1, s: (of[name]?.s ?? 0) + s, most: Math.max(of[name]?.most ?? 0, s) }
    }
    of.all = { threads: 0, s: seconds(readFileSync(`/proc/${server.pid}/stat`, 'utf8')), most: 0 }
  } catch {}
  return of
}
const writes = [], asked = Object.fromEntries(queries.map(([n]) => [n, []])), jobs = []
const start = performance.now()
for (let i = 0; i < bodies.length; i++) {
  const due = start + i * 1000 / 160
  if (due > performance.now()) await new Promise((r) => setTimeout(r, due - performance.now()))
  jobs.push(post('/v1/traces', bodies[i]).then((r) => note(r, writes)))
  if (i % 8 === 0) {
    const [name, path, q] = queries[(i / 8) % queries.length]
    jobs.push(post(path, JSON.stringify(q())).then((r) => note(r, asked[name])))
  }
}
await Promise.all(jobs)
const before = cpu() // after part 1: the CPU of the whole fixed rate, with its queries
// Part 2: which thread is the limit at full speed?
const fast = [], until = performance.now() + 30000
const again = Array.from({ length: 2000 }, request)
let at = 0, sent = 0
await Promise.all(Array.from({ length: 8 }, async () => {
  while (performance.now() < until) {
    // New ids for a body that goes out again: the text stays.
    const body = again[at++ % again.length].replace(/"traceId":"0/g, `"traceId":"${(1 + at % 15).toString(16)}`)
    note(await post('/v1/traces', body), fast)
    sent++
  }
}))
const threads = Object.entries(cpu()).map(([name, c]) => ({ name, threads: c.threads, cpu_s: +(c.s - (before[name]?.s ?? 0)).toFixed(2), most_of_one: +(c.most - (before[name]?.most ?? 0)).toFixed(2) }))
  .filter((t) => t.cpu_s >= 0.5).sort((a, b) => b.cpu_s - a.cpu_s)
let rss = null
try { rss = +readFileSync(`/proc/${server.pid}/status`, 'utf8').match(/VmHWM:\s+(\d+)/)[1] * 1024 } catch {}
server.removeAllListeners('exit')
const gone = new Promise((r) => server.on('exit', r))
server.kill('SIGTERM')
const code = await gone
console.log(JSON.stringify({ label, fixed_rate_cpu_s: before.all?.s ?? null, write_ms: sum(writes), query_ms: Object.fromEntries(Object.entries(asked).map(([k, v]) => [k, sum(v)])), full_speed: { requests_per_s: +(fast.length / 30).toFixed(1), spans_per_s: Math.round(fast.length * 20 / 30), mb_per_s: +(fast.length * again.reduce((n, b) => n + b.length, 0) / again.length / 30e6).toFixed(1), ms: sum(fast), threads }, not_200: bad, peak_rss_bytes: rss, exit: code }))
rmSync(dir, { recursive: true, force: true })
process.exit(0)
