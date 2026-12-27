// The 8 queries of bench/SPEC.md through the Node package (bindings/node), checked against truth.json in the same
// way as bench/magpie/src/main.rs: same store settings, same API call per query, same checks.
//   node bench/node/run.mjs <dev|small|heavy>
// Needs `npm run build` in bindings/node and `node bench/gen.mjs <profile>`. Ingests into bench/node/index-<profile>,
// runs the queries in a new process (SPEC.md protocol), deletes the store. Exit 1 on a wrong answer.
// Prints times but writes nothing to results/.
import fs from 'node:fs'
import path from 'node:path'
import readline from 'node:readline'
import { spawnSync } from 'node:child_process'
import { fileURLToPath } from 'node:url'
import { isDeepStrictEqual } from 'node:util'
import { Store } from '../../bindings/node/index.js'
import { checkQ4Trace, useQ4Ref } from '../fair.mjs'

const self = fileURLToPath(import.meta.url)
const [profile, phase] = process.argv.slice(2)
if (!profile) {
  console.error('usage: node bench/node/run.mjs <dev|small|heavy>')
  process.exit(2)
}
const data = path.join(path.dirname(self), '../../data', profile)
const dir = path.join(path.dirname(self), `index-${profile}`)
// bench/magpie variant zstd: core defaults, except no write log and no commit timer (the harness commits).
// PIECES=1 as in bench/magpie/run.sh: said here, never the default of the package.
const PIECES = process.env.PIECES || '0'
if (!['0', '1'].includes(PIECES)) {
  console.error(`PIECES must be 0 or 1, not ${PIECES}`)
  process.exit(2)
}
const opts = { durability: 'none', commitInterval: null, pieces: PIECES === '1' }
const COMMIT_EVERY_BYTES = 64 << 20
const BATCH = 1000
const RUNS = 8

const toSpan = (i) => ({
  traceId: i.traceId, spanId: i.spanId, parentSpanId: i.parentSpanId, name: i.name, kind: i.spanType, model: i.model,
  userId: i.userId, startedAt: i.startedAt, endedAt: i.endedAt, inputTokens: i.inputTokens, outputTokens: i.outputTokens,
  error: i.error, input: i.input, output: i.output,
})

async function ingest() {
  fs.rmSync(dir, { recursive: true, force: true })
  const t0 = performance.now()
  const store = await Store.open(dir, opts)
  const lines = readline.createInterface({ input: fs.createReadStream(path.join(data, 'spans.ndjson')), crlfDelay: Infinity })
  let batch = []
  let spans = 0
  let commits = 0
  let uncommitted = 0
  for await (const line of lines) {
    if (!line) continue
    uncommitted += Buffer.byteLength(line) + 1
    batch.push(toSpan(JSON.parse(line)))
    if (batch.length === BATCH) {
      spans += await store.write(batch)
      batch = []
      if (uncommitted >= COMMIT_EVERY_BYTES) {
        await store.commit()
        commits++
        uncommitted = 0
      }
    }
  }
  spans += await store.write(batch)
  await store.commit()
  commits++
  await store.close() // waits for merges
  console.log(`ingest spans=${spans} commits=${commits} seconds=${((performance.now() - t0) / 1000).toFixed(3)}`)
}

/** RUNS timed runs of `run`; every result is checked against `want`. */
async function bench(run, want) {
  const times = []
  let err = null
  let got
  for (let i = 0; i < RUNS; i++) {
    const t = performance.now()
    got = await run()
    times.push(performance.now() - t)
    // `want` is the answer, or a function that checks the answer (null = right, else why it is wrong); outside the timer
    if (!err && (typeof want === 'function' ? (err = want(got)) : !isDeepStrictEqual(got, want))) {
      err ??= `MISMATCH got ${JSON.stringify(got).slice(0, 400)} want ${JSON.stringify(want).slice(0, 400)}`
    }
  }
  const warm = times.slice(1).sort((a, b) => a - b)
  return { ok: !err, cold: times[0], warmMedian: warm[warm.length >> 1], note: err ?? (typeof want === 'function' ? 'checked' : JSON.stringify(got).slice(0, 80)) }
}

async function query() {
  const truth = JSON.parse(fs.readFileSync(path.join(data, 'truth.json'), 'utf8'))
  useQ4Ref(data) // the reference of the Q4 value check (bench/q4-ref.mjs), read before any timer
  const { RARE: rare, COMMON: common, PHRASE: phrase } = truth.needles
  const { AGG_FROM: aggFrom, Q5_USER: q5User, Q7_MODEL: q7Model } = truth.params
  const store = await Store.open(dir, { ...opts, readOnly: true })
  const spans = await store.spanCount()
  const checks = [['span_count', spans === truth.spans, `${spans} spans in store, truth ${truth.spans}`]]

  const q = {}
  q.Q1 = await bench(() => store.count({ text: { words: rare } }), truth.q1_rare_spans)
  q.Q2 = await bench(
    async () => (await store.search({ filter: { text: { words: common } }, sort: 'newest', limit: 50 })).map((h) => h.spanId),
    truth.q2_newest50,
  )
  q.Q3 = await bench(() => store.count({ text: { phrase } }), truth.q3_phrase_spans)
  // Q4: whole spans, input and output decoded in the client. The time is for all traces of the run together.
  let q4Bytes = 0
  q.Q4 = await bench(async () => {
    q4Bytes = 0
    const traces = []
    for (const t of truth.q4_traces) {
      const sp = await store.getTrace(t.traceId)
      q4Bytes += sp.reduce((a, s) => a + s.input.length + s.output.length, 0)
      traces.push(sp)
    }
    return traces
  }, (traces) => {
    // The same check as bench/fair.mjs checkQ4Trace: every span, all 14 values equal to the data (the package calls spanType `kind`).
    for (const [i, t] of truth.q4_traces.entries()) {
      const [ok, why] = checkQ4Trace(traces[i].map((s) => ({ ...s, spanType: s.kind })), t)
      if (!ok) return `MISMATCH ${why}`
    }
    return null
  })
  q.Q4.note += ` (${truth.q4_traces.length} traces per run, input+output chars ${q4Bytes})`
  q.Q5 = await bench(
    async () => (await store.findTraces({ filter: { userId: q5User }, limit: 50 })).traces.map((t) => t.traceId),
    truth.q5_newest50,
  )
  q.Q6 = await bench(async () => {
    const rows = await store.aggregate({ filter: { kind: 'model_generation', from: aggFrom }, groupBy: { field: 'model' }, metrics: ['totalTokens'] })
    return Object.fromEntries(rows.map((r) => [r.key ?? '(no model)', r.sums[0]]))
  }, truth.q6_tokens_by_model)
  q.Q7 = await bench(async () => {
    const l = await store.findTraces({
      anySpan: [{ kind: 'tool_call', hasError: true }, { kind: 'model_generation', model: q7Model }],
      limit: 50,
    })
    return [l.count, l.traces.map((t) => t.traceId)]
  }, [truth.q7_traces, truth.q7_newest50])
  q.Q8 = await bench(() => store.count({ text: { words: common }, kind: 'tool_call', from: aggFrom }), truth.q8_spans)
  await store.close()

  console.log(`pieces ${opts.pieces}`)
  console.log('times are not results: they count only from a timed run on a quiet machine (AGENTS.md rule 2)')
  for (const [name, ok, note] of checks) console.log(`${name} ok=${ok} ${note}`)
  for (const [k, v] of Object.entries(q)) {
    console.log(`${k} ok=${v.ok} cold_ms=${v.cold.toFixed(3)} warm_median_ms=${v.warmMedian.toFixed(3)} ${v.note}`)
  }
  if (checks.some((c) => !c[1]) || Object.values(q).some((v) => !v.ok)) {
    console.error('at least one query returned a wrong answer')
    return 1
  }
  return 0
}

if (phase === 'query') {
  process.exit(await query())
} else {
  let status = 1
  try {
    await ingest()
    status = spawnSync(process.execPath, [self, profile, 'query'], { stdio: 'inherit' }).status ?? 1
  } finally {
    fs.rmSync(dir, { recursive: true, force: true })
  }
  process.exit(status)
}
