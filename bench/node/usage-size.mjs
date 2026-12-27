// Loads a bench/gen.mjs spans.ndjson into a new store through the Node package, as bench/magpie does (`to_span`),
// and prints the bytes of the store by kind of file. Counts and bytes only: no times.
// usage: node bench/node/usage-size.mjs <bindings/node dir> <spans.ndjson> <store dir> plain|usage
import fs from 'node:fs'
import path from 'node:path'
import readline from 'node:readline'

const [pkg, file, dir, mode] = process.argv.slice(2)
const { Store } = await import(path.join(pkg, 'index.js'))
fs.rmSync(dir, { recursive: true, force: true })
const s = await Store.open(dir, { durability: 'none', commitInterval: null, pieces: false })
let batch = []
let [spans, withUsage] = [0, 0]
// U+2028 and U+2029 end a line for readline; the generator's words have none (AGENTS.md).
for await (const line of readline.createInterface({ input: fs.createReadStream(file), crlfDelay: Infinity })) {
  const i = JSON.parse(line)
  const span = {
    traceId: i.traceId, spanId: i.spanId, parentSpanId: i.parentSpanId, name: i.name, kind: i.spanType, model: i.model, userId: i.userId,
    startedAt: i.startedAt, endedAt: i.endedAt, inputTokens: i.inputTokens, outputTokens: i.outputTokens, error: i.error, input: i.input, output: i.output,
  }
  if (mode === 'usage' && span.kind === 'model_generation' && span.inputTokens > 0) {
    // Every model call gets all six fields, with values that differ from span to span.
    span.cacheReadTokens = Math.floor(span.inputTokens / 2)
    span.cacheWriteTokens = Math.floor(span.inputTokens / 10)
    span.reasoningTokens = Math.floor(span.outputTokens / 4)
    span.timeToFirstTokenMs = Math.floor((span.endedAt - span.startedAt) / 5)
    span.inputCost = (span.inputTokens * 2500) / 1e9
    span.outputCost = (span.outputTokens * 10000) / 1e9
    withUsage++
  }
  batch.push(span)
  spans++
  if (batch.length === 2000) {
    await s.write(batch)
    batch = []
  }
}
await s.write(batch)
await s.commit()
const [spanCount, traceCount, segments] = [await s.spanCount(), await s.traceCount(), await s.segmentCount()]
await s.close()

const byKind = {}
let total = 0
for (const [sub, index] of [['', 'spans'], ['traces', 'traces']]) {
  for (const name of fs.readdirSync(path.join(dir, sub))) {
    const st = fs.statSync(path.join(dir, sub, name))
    if (!st.isFile()) continue
    const ext = name.includes('.') ? name.slice(name.lastIndexOf('.') + 1) : name
    const key = `${index}.${/^[0-9a-f]{32}/.test(name) ? ext : 'other'}`
    byKind[key] = (byKind[key] ?? 0) + st.size
    total += st.size
  }
}
console.log(JSON.stringify({ mode, spans, withUsage, spanCount, traceCount, spanSegmentsBeforeClose: segments, totalBytes: total, bytes: byKind }))
