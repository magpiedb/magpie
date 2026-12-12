// The tables of F-T-1: node table.mjs <runs.jsonl> [main] [new]
import fs from 'node:fs'
const [file, a = 'main', b = 'new'] = process.argv.slice(2)
const runs = fs.readFileSync(file, 'utf8').split('\n').filter(Boolean).map((l) => JSON.parse(l))
const mid = (xs) => { const s = [...xs].sort((x, y) => x - y), h = s.length >> 1; return s.length % 2 ? s[h] : (s[h - 1] + s[h]) / 2 }
const span = (xs, f = (x) => x.toFixed(1)) => `${f(mid(xs))} (${f(Math.min(...xs))} to ${f(Math.max(...xs))}; ${xs.length})`
const pct = (x, y) => `${((y / x - 1) * 100).toFixed(1).replace(/^(?=\d)/, '+')}%`
const cpu = (r) => r.user_s + r.sys_s, mb = (x) => (x / 2 ** 20).toFixed(0)
const bad = runs.filter((r) => r.rc !== 0 || [r.load, r.merged].some((m) => m && m.q_ok !== m.q_n))
console.log(`${runs.length} loads, ${bad.length} of them with a failed step or a wrong answer${bad.length ? ': ' + bad.map((r) => r.label) : ''}\n`)
const keys = [...new Set(runs.map((r) => `${r.set} ${r.durability}`))]
const of = (key, bin) => runs.filter((r) => `${r.set} ${r.durability}` === key && r.bin === bin)
console.log(`| data set, write log | ${a}, s | ${b}, s | | CPU s | own memory, MiB | merges after it, s | disk after the load | disk after the merges |\n|---|---:|---:|---:|---|---|---|---:|---:|`)
for (const k of keys) {
  const [x, y] = [of(k, a), of(k, b)]
  if (!x.length || !y.length) continue
  const m = (rs, f) => mid(rs.map(f))
  console.log(`| ${k} | ${span(x.map((r) => r.seconds))} | ${span(y.map((r) => r.seconds))} | ${pct(m(x, (r) => r.seconds), m(y, (r) => r.seconds))} | ${m(x, cpu).toFixed(0)}, ${m(y, cpu).toFixed(0)} | ${mb(m(x, (r) => r.peak_anon_bytes))}, ${mb(m(y, (r) => r.peak_anon_bytes))} | ${m(x, (r) => r.merge?.merge_seconds).toFixed(1)}, ${m(y, (r) => r.merge?.merge_seconds).toFixed(1)} | ${pct(m(x, (r) => r.load.L), m(y, (r) => r.load.L))} | ${pct(m(x, (r) => r.merged.L), m(y, (r) => r.merged.L))} |`)
}
for (const when of ['load', 'merged']) {
  console.log(`\nQueries after the ${when === 'load' ? 'load' : 'merges'}: the median of the rounds of p50 in ms, ${a} then ${b}\n`)
  console.log('| data set | ' + [1, 2, 3, 4, 5, 6, 7, 8].map((q) => `Q${q}`).join(' | ') + ' |\n|---|' + '---|'.repeat(8))
  for (const k of keys) {
    const [x, y] = [of(k, a), of(k, b)].map((rs) => rs.filter((r) => r[when]?.q_n === 8))
    if (!x.length || !y.length) continue
    console.log(`| ${k} | ` + [1, 2, 3, 4, 5, 6, 7, 8].map((q) => {
      const [p, n] = [x, y].map((rs) => mid(rs.map((r) => r[when].p50_ms[`Q${q}`])))
      return `${p.toPrecision(3)}, ${n.toPrecision(3)} (${pct(p, n)})`
    }).join(' | ') + ' |')
  }
}
