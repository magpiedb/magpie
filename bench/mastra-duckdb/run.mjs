// BASELINE: Mastra's real DuckDB observability store, through its public API only. No SQL of ours.
// usage: node bench/mastra-duckdb/run.mjs ingest|query <profile>
//
// Write path = Mastra's own MastraStorageExporter (observability/mastra/src/exporters/mastra-storage.ts),
// fed the same events a live agent run emits: SPAN_STARTED, token + duration metrics, SPAN_ENDED.
// The exporter batches (1000 events) and calls batchCreateSpans / batchCreateMetrics itself.
import fs from 'node:fs';
import path from 'node:path';
import readline from 'node:readline';
import { randomUUID } from 'node:crypto';
import { execFileSync } from 'node:child_process';

const MASTRA = process.env.MASTRA_REPO;
if (!MASTRA) throw new Error('set MASTRA_REPO to a built checkout of the mastra repo');
const { DuckDBStore } = await import(`${MASTRA}/stores/duckdb/dist/index.js`);
const { MastraStorageExporter } = await import(`${MASTRA}/observability/mastra/dist/index.js`);
const core = await import(`${MASTRA}/packages/core/dist/storage/index.js`);

const [mode, profile = 'dev'] = process.argv.slice(2);
const root = path.resolve(import.meta.dirname, '../..');
const dataDir = path.join(root, 'data', profile);
const ndjson = path.join(dataDir, 'spans.ndjson');
const dbFile = path.join(import.meta.dirname, '.data', `${profile}.duckdb`);
const resultFile = path.join(root, 'results', `mastra-duckdb-api-${profile}.json`);
const truth = JSON.parse(fs.readFileSync(path.join(dataDir, 'truth.json'), 'utf8'));
const { AGG_FROM, END, Q5_USER, Q7_MODEL } = truth.params;
fs.mkdirSync(path.dirname(dbFile), { recursive: true });

const TOKENS_IN = 'mastra_model_total_input_tokens';
const TOKENS_OUT = 'mastra_model_total_output_tokens';

// Streams the ndjson one line at a time (heavy is 4.8 GB), grouped per trace. Root span is the first line of a trace.
async function* traces() {
  const rl = readline.createInterface({ input: fs.createReadStream(ndjson, { highWaterMark: 8 << 20 }), crlfDelay: Infinity });
  let group = [];
  for await (const line of rl) {
    if (!line) continue;
    const span = JSON.parse(line);
    if (group.length && group[0].traceId !== span.traceId) {
      yield group;
      group = [];
    }
    group.push(span);
  }
  if (group.length) yield group;
}

if (mode === 'ingest') {
  for (const f of [dbFile, `${dbFile}.wal`]) fs.rmSync(f, { force: true });
  const t0 = process.hrtime.bigint();
  const store = new DuckDBStore({ path: dbFile }); // Mastra defaults: memoryLimit 2GB, threads = cores
  await store.init();
  const drops = [];
  const exporter = new MastraStorageExporter(); // Mastra defaults: maxBatchSize 1000, event-sourced strategy for DuckDB
  await exporter.init({ mastra: { getStorage: () => store }, emitDropEvent: e => drops.push(e) });

  // Our data has no provider. Real Mastra spans always have one, and the metric row only gets its
  // `model` column when provider + model are both set (auto-extract.ts:95). So we derive it from the model name.
  const provider = m => (m.startsWith('gpt') ? 'openai' : m.startsWith('claude') ? 'anthropic' : 'google');
  const DURATION = { agent_run: 'mastra_agent_duration_ms', model_generation: 'mastra_model_duration_ms', tool_call: 'mastra_tool_duration_ms' };

  const exported = (s, ended) => ({
    id: s.spanId,
    traceId: s.traceId,
    parentSpanId: s.parentSpanId ?? undefined,
    isRootSpan: !s.parentSpanId,
    name: s.name,
    type: s.spanType,
    isEvent: false,
    startTime: new Date(s.startedAt),
    endTime: ended ? new Date(s.endedAt) : undefined,
    metadata: { userId: s.userId }, // record-builders.ts:184 lifts metadata.userId into the userId column
    attributes: s.model
      ? { model: s.model, provider: provider(s.model), ...(ended ? { usage: { inputTokens: s.inputTokens, outputTokens: s.outputTokens } } : {}) }
      : undefined,
    input: s.input,
    output: ended ? s.output : undefined,
    errorInfo: ended && s.error ? { message: s.error } : undefined,
  });
  const start = s => exporter.exportTracingEvent({ type: 'span_started', exportedSpan: exported(s, false) });
  const metric = (s, name, value, labels, extra = {}) =>
    exporter.onMetricEvent({
      type: 'metric',
      metric: {
        metricId: randomUUID(),
        timestamp: new Date(s.endedAt), // live Mastra stamps `new Date()` when the span ends (context/metrics.ts:82)
        traceId: s.traceId,
        spanId: s.spanId,
        name,
        value,
        labels,
        correlationContext: { traceId: s.traceId, spanId: s.spanId, userId: s.userId },
        metadata: { userId: s.userId },
        ...extra,
      },
    });
  // Same order as instances/base.ts:869-893: auto-extracted metrics first, then SPAN_ENDED.
  const end = async s => {
    await metric(s, DURATION[s.spanType], s.endedAt - s.startedAt, { status: s.error ? 'error' : 'ok' });
    if (s.model) {
      // estimator.ts:20: an unknown model still gets provider + model, with a pricing error.
      const costContext = { provider: provider(s.model), model: s.model, costMetadata: { error: 'no_matching_model' } };
      const usageId = randomUUID();
      await metric(s, TOKENS_IN, s.inputTokens, {}, { costContext, usageId });
      await metric(s, TOKENS_OUT, s.outputTokens, {}, { costContext, usageId });
    }
    await exporter.exportTracingEvent({ type: 'span_ended', exportedSpan: exported(s, true) });
  };

  let spans = 0;
  for await (const [rootSpan, ...children] of traces()) {
    await start(rootSpan);
    for (const child of children) {
      await start(child);
      await end(child);
    }
    await end(rootSpan);
    spans += children.length + 1;
  }
  await exporter.shutdown();
  await store.close(); // clean close = checkpoint; data is durable in the .duckdb file
  const seconds = Number(process.hrtime.bigint() - t0) / 1e9;
  if (drops.length) throw new Error(`exporter dropped events: ${JSON.stringify(drops.slice(0, 3))}`);
  if (spans !== truth.spans) throw new Error(`read ${spans} spans, truth says ${truth.spans}`);
  const disk = [dbFile, `${dbFile}.wal`].reduce((n, f) => n + (fs.existsSync(f) ? fs.statSync(f).size : 0), 0);
  fs.writeFileSync(`${dbFile}.ingest.json`, JSON.stringify({ seconds, disk }));
  console.log(JSON.stringify({ profile, spans, ingest_seconds: +seconds.toFixed(2), disk_bytes: disk }));
  process.exit(0);
}

// ---------------------------------------------------------------- query

// Q6 through the API is a nearby question (window on metric time = span END, not span START).
// Its truth is computed here from the ndjson, with no store involved.
const ownQ6 = {};
for await (const group of traces())
  for (const s of group)
    if (s.spanType === 'model_generation' && s.endedAt >= AGG_FROM) ownQ6[s.model] = (ownQ6[s.model] ?? 0) + s.inputTokens + s.outputTokens;

const store = new DuckDBStore({ path: dbFile });
await store.init();
const obs = await store.getStore('observability');

// The trace APIs need a time range and cap it at 31 days. Use the newest 31 days of the data.
const timeRange = { from: new Date(END + 1 - 31 * 86_400_000).toISOString(), to: new Date(END + 1).toISOString() };
const eq = (field, literal) => ({ op: 'eq', left: { path: field }, right: { literal } });
const spansSome = (...args) => ({ spans: { some: { op: 'and', args } } });
const q7Where = {
  op: 'and',
  args: [
    spansSome(eq('spanType', 'tool_call'), { op: 'exists', path: 'error' }),
    spansSome(eq('spanType', 'model_generation'), eq('model', Q7_MODEL)),
  ],
};
// Same two steps as the server handlers (observability-new-endpoints.ts:337,480): parse, plan, call the store.
const queryTraces = req => obs.queryTraces(core.planTraceQuery(core.parseTraceQueryRequest(req)));
const aggregateTraces = req => obs.aggregateTraces(core.planTraceAggregate(core.parseTraceAggregateRequest(req)));
const count = async where => (await aggregateTraces({ timeRange, where, measures: ['count'] })).rows[0]?.measures.count ?? 0;
const same = (a, b) => JSON.stringify(a) === JSON.stringify(b);
const sortKeys = o => Object.fromEntries(Object.entries(o).sort());

// Ingest check, not timed: every trace must be visible through the API before any number counts.
const visible = await count(undefined);
if (visible !== truth.traces) throw new Error(`store shows ${visible} traces, truth says ${truth.traces}`);

const noText = what =>
  `not supported by API: no public method searches span input/output text. The only text operator, "matches", is allowed on span name and feedback comment only (packages/core trace-query.ts TRACE_QUERY_FIELD_REGISTRY). ${what}`;

const Q = {
  Q1: { unsupported: noText('Cannot count spans that contain a word.') },
  Q2: { unsupported: noText('Cannot list spans that contain a word.') },
  Q3: { unsupported: noText('Cannot count spans that contain a phrase.') },
  Q4: {
    // One run = getTrace for each of the 20 sample traces. The reported time is the median per trace.
    perItem: true,
    run: async () => {
      const times = [];
      let bad = 0;
      let chars = 0;
      for (const t of truth.q4_traces) {
        const t0 = performance.now();
        const res = await obs.getTrace({ traceId: t.traceId });
        times.push(performance.now() - t0);
        if (res?.spans.length !== t.spans) bad++;
        for (const s of res?.spans ?? []) {
          if (typeof s.input !== 'string' || typeof s.output !== 'string') bad++;
          else chars += s.input.length + s.output.length;
        }
      }
      return { times, ok: bad === 0, note: `getTrace({traceId}) x${truth.q4_traces.length}, median per trace. payload_chars=${chars}` };
    },
  },
  Q5: {
    run: async () => {
      const res = await queryTraces({ timeRange, where: eq('userId', Q5_USER), page: { limit: 50 } });
      return { ok: same(res.traces.map(t => t.traceId), truth.q5_newest50), note: `queryTraces, where userId eq, newest 31 days. rows=${res.traces.length}` };
    },
  },
  Q6: {
    run: async () => {
      const res = await obs.getMetricBreakdown(
        core.getMetricBreakdownArgsSchema.parse({
          name: [TOKENS_IN, TOKENS_OUT],
          groupBy: ['model'],
          aggregation: 'sum',
          filters: { timestamp: { start: new Date(AGG_FROM) } },
        }),
      );
      const got = Object.fromEntries(res.groups.map(g => [g.dimensions.model, g.value]));
      const spec = same(sortKeys(got), sortKeys(truth.q6_tokens_by_model));
      return {
        ok: same(sortKeys(got), sortKeys(ownQ6)),
        note: `API answers: token sum per model from token METRIC rows with metric time >= AGG_FROM (getMetricBreakdown). Metric time is the generation END, so this is "endedAt >= AGG_FROM", not the SPEC "startedAt >= AGG_FROM". Checked against our own ndjson scan. Equals SPEC truth too: ${spec}. No API groups spans by model.`,
      };
    },
  },
  Q7: {
    // One run = two calls: aggregateTraces for the count, queryTraces for the newest 50.
    run: async () => {
      const n = await count(q7Where);
      const res = await queryTraces({ timeRange, where: q7Where, page: { limit: 50 } });
      return {
        ok: n === truth.q7_traces && same(res.traces.map(t => t.traceId), truth.q7_newest50),
        note: `aggregateTraces(count) + queryTraces, two spans.some clauses, newest 31 days. count=${n}`,
      };
    },
  },
  Q8: { unsupported: noText('querySpans can filter spanType and startedAt, but returns pages of spans (no count) and cannot filter on text.') },
};

const med = a => [...a].sort((x, y) => x - y)[a.length >> 1];
const r2 = x => +x.toFixed(2);
const queries = {};
for (const [id, q] of Object.entries(Q)) {
  if (q.unsupported) {
    queries[id] = { ok: false, status: 'unsupported', cold_ms: null, warm_ms: [], note: q.unsupported }; // declared in Q (bench/report.mjs: n/a)
    continue;
  }
  const ms = [];
  let ok = true;
  let note = '';
  try {
    for (let i = 0; i < 8; i++) {
      const t0 = performance.now();
      const res = await q.run();
      ms.push(q.perItem ? med(res.times) : performance.now() - t0);
      ok &&= res.ok;
      note = res.note;
    }
    if (!ok) note = `RESULT DOES NOT MATCH. ${note}`;
  } catch (e) {
    ok = false;
    note = `error: ${e.message}`;
  }
  queries[id] = { ok, status: ok ? 'ok' : 'fail', cold_ms: ms.length ? r2(ms[0]) : null, warm_ms: ms.slice(1).map(r2), note: `${note} (cold = new process, OS cache may be warm)` };
  console.log(id, ok, queries[id].cold_ms, med(queries[id].warm_ms.length ? queries[id].warm_ms : [0]));
}

// Q5 can also be asked with the older listTraces method (returns full root spans). Timed the same way, kept in the note.
{
  const ms = [];
  let ok = true;
  for (let i = 0; i < 8; i++) {
    const t0 = performance.now();
    const res = await obs.listTraces({ filters: { userId: Q5_USER }, pagination: { page: 0, perPage: 50 }, orderBy: { field: 'startedAt', direction: 'DESC' } });
    ms.push(performance.now() - t0);
    ok &&= same(res.spans.map(s => s.traceId), truth.q5_newest50);
  }
  queries.Q5.note += ` Alt listTraces({filters:{userId}}): ok=${ok}, first_ms=${r2(ms[0])}, median_next7_ms=${r2(med(ms.slice(1)))} (ran after the other queries, so not cold).`;
}
await store.close();

const ingest = JSON.parse(fs.readFileSync(`${dbFile}.ingest.json`, 'utf8'));
const pkg = p => JSON.parse(fs.readFileSync(`${MASTRA}/${p}/package.json`, 'utf8')).version;
const commit = execFileSync('git', ['-C', MASTRA, 'log', '-1', '--format=%h']).toString().trim();
fs.writeFileSync(
  resultFile,
  JSON.stringify(
    {
      engine: 'mastra-duckdb',
      variant: 'api',
      profile,
      version: `mastra@${commit}: @mastra/duckdb ${pkg('stores/duckdb')}, @mastra/core ${pkg('packages/core')}, @mastra/observability ${pkg('observability/mastra')}, @duckdb/node-api ${pkg('stores/duckdb/node_modules/@duckdb/node-api')}`,
      settings:
        'All Mastra defaults: DuckDBStore memoryLimit 2GB, threads = cores; MastraStorageExporter maxBatchSize 1000, event-sourced strategy. No index (the store makes none). Ingest also writes what a live run writes: 3 span_events rows per span (start, start, end; input stored 2 times) and metric rows (1 duration per span, 2 token per model call). Ingest runs in 1 process with the JSON parse of the source file.',
      ingest_seconds: r2(ingest.seconds),
      ingest_spans_per_sec: Math.round(truth.spans / ingest.seconds),
      disk_bytes: ingest.disk,
      raw_bytes: truth.bytes,
      queries,
    },
    null,
    1,
  ),
);
console.log(`wrote ${resultFile}`);
process.exit(0);
