// node drv.mjs <folder of the magpiedb package> <store> <options JSON> <in.jsonl> <out.jsonl>: one call per line in, one answer per line out.
import { readFileSync, openSync, writeSync } from 'node:fs'
import { createRequire } from 'node:module'
const [pkg, dir, opts, inp, outp] = process.argv.slice(2)
const { Store } = createRequire(pkg + '/package.json')(pkg)
const st = await Store.open(dir, JSON.parse(opts))
const out = openSync(outp, 'w')
for (const line of readFileSync(inp, 'utf8').split('\n')) {
  if (!line) continue
  const { call, arg, walk } = JSON.parse(line)
  let r
  try {
    if (call === 'export' || call === 'exportScores') {
      const l = []
      for await (const c of st[call](arg)) l.push(...c.split('\n').filter(Boolean))
      r = { ok: call === 'export' ? l : l.sort() }
    } else if (walk) {
      const pages = []
      for (let cursor = null, n = 0; n < 200; n++) { const p = await st[call]({ ...arg, cursor }); pages.push(p); if (!(cursor = p.nextCursor)) break }
      r = { ok: pages }
    } else r = { ok: (await st[call](...(arg === undefined || arg === null ? [] : [arg]))) ?? null }
  } catch (e) { r = { err: String(e.message) } }
  writeSync(out, JSON.stringify(r) + '\n')
}
await st.close()
