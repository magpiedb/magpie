// ClickHouse harness. usage: node bench/clickhouse/bench.mjs <ingest|query> <profile> <mastra|textindex>
import fs from 'node:fs';
import path from 'node:path';
import { createClient } from '@clickhouse/client';

const [phase, profile, variant] = process.argv.slice(2);
if (!['ingest', 'query'].includes(phase) || !profile || !['mastra', 'textindex'].includes(variant))
  throw new Error('usage: bench.mjs <ingest|query> <profile> <mastra|textindex>');

const ROOT = path.resolve(import.meta.dirname, '../..');
const dataDir = path.join(ROOT, 'data', profile);
const ndjson = path.join(dataDir, 'spans.ndjson');
const truth = JSON.parse(fs.readFileSync(path.join(dataDir, 'truth.json'), 'utf8'));
const stateFile = path.join(import.meta.dirname, '.data', `ingest-${variant}-${profile}.json`);
const DB = 'tracestore';
const url = process.env.CH_URL ?? 'http://localhost:18123';

// INGEST_SETTINGS: max_insert_block_size_bytes caps parse blocks by bytes (default 0 = rows only,
// 1M rows of ~50 KB spans would not fit the 6 GB container). Value equals the default min squash size.
const INGEST_SETTINGS = { max_insert_block_size_bytes: '268402944' };

const ch = createClient({ url, database: 'default', request_timeout: 3_600_000, compression: { request: false, response: false },
  clickhouse_settings: { send_progress_in_http_headers: 1, http_headers_progress_interval_ms: '10000' } }); // keeps long ingest HTTP alive

// ---- DDL: copied from mastra/stores/clickhouse/src/storage/domains/observability/v-next/ddl.ts ----
const COLS = `
  dedupeKey String, traceId String, spanId String, parentSpanId Nullable(String), experimentId Nullable(String),
  entityType LowCardinality(Nullable(String)), entityId Nullable(String), entityName Nullable(String), entityVersionId Nullable(String),
  parentEntityVersionId Nullable(String), parentEntityType LowCardinality(Nullable(String)), parentEntityId Nullable(String), parentEntityName Nullable(String),
  rootEntityVersionId Nullable(String), rootEntityType LowCardinality(Nullable(String)), rootEntityId Nullable(String), rootEntityName Nullable(String),
  userId Nullable(String), organizationId Nullable(String), resourceId Nullable(String), runId Nullable(String), sessionId Nullable(String),
  threadId Nullable(String), requestId Nullable(String), environment LowCardinality(Nullable(String)), executionSource LowCardinality(Nullable(String)),
  serviceName LowCardinality(Nullable(String)),
  name String, spanType LowCardinality(String), isEvent Bool DEFAULT false, startedAt DateTime64(3, 'UTC'), endedAt DateTime64(3, 'UTC'),
  tags Array(LowCardinality(String)) DEFAULT [], metadataSearch Map(LowCardinality(String), String) DEFAULT map(),
  attributes Nullable(String), scope Nullable(String), links Nullable(String), input Nullable(String), output Nullable(String),
  error Nullable(String), metadataRaw Nullable(String), requestContext Nullable(String)`;
const TEXT_IDX = variant === 'textindex'
  ? `,\n  INDEX idx_input input TYPE text(tokenizer = splitByNonAlpha),\n  INDEX idx_output output TYPE text(tokenizer = splitByNonAlpha)`
  : '';
const DDL = [
  `DROP DATABASE IF EXISTS ${DB} SYNC`,
  `CREATE DATABASE ${DB}`,
  `CREATE TABLE ${DB}.mastra_span_events (${COLS}${TEXT_IDX})
   ENGINE = ReplacingMergeTree PARTITION BY toDate(endedAt) ORDER BY (traceId, endedAt, spanId, dedupeKey)`,
  `CREATE TABLE ${DB}.mastra_trace_roots (${COLS},
   INDEX idx_traceId traceId TYPE bloom_filter(0.01) GRANULARITY 1)
   ENGINE = ReplacingMergeTree PARTITION BY toDate(endedAt) ORDER BY (startedAt, traceId, dedupeKey)`,
  `CREATE MATERIALIZED VIEW ${DB}.mastra_mv_trace_roots TO ${DB}.mastra_trace_roots AS
   SELECT * FROM ${DB}.mastra_span_events WHERE parentSpanId IS NULL`,
];

// Map our 14 fields the way Mastra's spanRecordToRow (helpers.ts) does: dedupeKey = traceId:spanId,
// input/output/error JSON-encoded (jsonEncode = JSON.stringify), model + token usage inside the attributes JSON.
const INSERT = `INSERT INTO ${DB}.mastra_span_events
  (dedupeKey, traceId, spanId, parentSpanId, userId, name, spanType, startedAt, endedAt, attributes, input, output, error)
SELECT concat(traceId, ':', spanId), traceId, spanId, parentSpanId, userId, name, spanType,
  fromUnixTimestamp64Milli(startedAt, 'UTC'), fromUnixTimestamp64Milli(endedAt, 'UTC'),
  if(spanType = 'model_generation', concat('{"model":', toJSONString(assumeNotNull(model)), ',"usage":{"inputTokens":',
     toString(inputTokens), ',"outputTokens":', toString(outputTokens), '}}'), NULL),
  toJSONString(input), toJSONString(output), if(isNull(error), NULL, toJSONString(assumeNotNull(error)))
FROM input('traceId String, userId String, spanId String, parentSpanId Nullable(String), name String, spanType String,
  model Nullable(String), startedAt Int64, endedAt Int64, inputTokens UInt64, outputTokens UInt64, error Nullable(String),
  input String, output String')
FORMAT JSONEachRow`;

async function ingest() {
  for (const q of DDL) await ch.command({ query: q });
  const t0 = performance.now();
  await ch.exec({ query: INSERT, values: fs.createReadStream(ndjson, { highWaterMark: 8 << 20 }), clickhouse_settings: INGEST_SETTINGS });
  // Merge to one steady state (ReplacingMergeTree dedupe done, every skip index built on final parts).
  for (const t of ['mastra_span_events', 'mastra_trace_roots'])
    await ch.command({ query: `OPTIMIZE TABLE ${DB}.${t} FINAL`, clickhouse_settings: { alter_sync: '2' } });
  const ingest_seconds = (performance.now() - t0) / 1000;
  const parts = await rows(`SELECT table, sum(bytes_on_disk) b, sum(rows) r, count() n FROM system.parts
    WHERE active AND database = '${DB}' GROUP BY table`);
  const idx = await rows(`SELECT table, name, sum(data_compressed_bytes) b FROM system.data_skipping_indices
    WHERE database = '${DB}' GROUP BY table, name`);
  const disk_bytes = parts.reduce((s, p) => s + Number(p.b), 0);
  const spanRows = Number(parts.find(p => p.table === 'mastra_span_events')?.r ?? 0);
  if (spanRows !== truth.spans) throw new Error(`ingested ${spanRows} spans, truth says ${truth.spans}`);
  const state = { ingest_seconds, ingest_spans_per_sec: Math.round(truth.spans / ingest_seconds), disk_bytes,
    raw_bytes: fs.statSync(ndjson).size, parts, skip_indexes: idx };
  fs.writeFileSync(stateFile, JSON.stringify(state, null, 1));
  console.log(JSON.stringify(state));
}

async function rows(query, query_params) {
  const rs = await ch.query({ query, query_params, format: 'JSONEachRow' });
  return rs.json();
}

// ---- Word / phrase predicates ----
// mastra: Mastra has no input/output text search. Its only whole-word matcher is the `text` predicate
// compiler in v-next/trace-query.ts (compileScalarPredicate, type 'text'); we apply that exact SQL to input OR output.
const mastraWords = col => `concat(' ', replaceAll(lowerUTF8(replaceRegexpAll(replaceAll(normalizeUTF8NFC(${col}), 'İ', 'i'), '[^\\\\p{L}\\\\p{M}\\\\p{N}]+', ' ')), 'ς', 'σ'), ' ')`;
const mastraMatch = (p) => `(ifNull(position(${mastraWords('input')}, {${p}:String}) > 0, 0) OR ifNull(position(${mastraWords('output')}, {${p}:String}) > 0, 0))`;
const word = variant === 'mastra'
  ? p => mastraMatch(p)
  : p => `(hasToken(input, {${p}:String}) OR hasToken(output, {${p}:String}))`;
const phrase = variant === 'mastra'
  ? p => mastraMatch(p)
  : p => `(hasPhrase(input, {${p}:String}) OR hasPhrase(output, {${p}:String}))`;
const { RARE, COMMON, PHRASE } = truth.needles;
const { AGG_FROM, Q5_USER, Q7_MODEL } = truth.params;
// mastra matcher wants ' word ' (space padded); text index functions want the bare token / phrase.
const pad = s => (variant === 'mastra' ? ` ${s} ` : s);
const S = `${DB}.mastra_span_events`, R = `${DB}.mastra_trace_roots`;
const aggFrom = `fromUnixTimestamp64Milli(toInt64({aggFrom:Int64}), 'UTC')`;

const eq = (a, b) => JSON.stringify(a) === JSON.stringify(b);
const QUERIES = {
  Q1: {
    run: async () => Number((await rows(`SELECT count() c FROM ${S} WHERE ${word('w')}`, { w: pad(RARE) }))[0].c),
    check: v => (v === truth.q1_rare_spans ? '' : `got ${v}, want ${truth.q1_rare_spans}`),
  },
  Q2: {
    run: async () => (await rows(`SELECT spanId FROM ${S} WHERE ${word('w')} ORDER BY startedAt DESC, spanId ASC LIMIT 50`,
      { w: pad(COMMON) })).map(r => r.spanId),
    check: v => (eq(v, truth.q2_newest50) ? '' : `newest50 mismatch (got ${v.length}, first ${v[0]})`),
  },
  Q3: {
    run: async () => Number((await rows(`SELECT count() c FROM ${S} WHERE ${phrase('p')}`, { p: pad(PHRASE) }))[0].c),
    check: v => (v === truth.q3_phrase_spans ? '' : `got ${v}, want ${truth.q3_phrase_spans}`),
  },
  Q4: {
    perTrace: true,
    run: async traceId => {
      const r = await rows(`SELECT traceId, userId, spanId, parentSpanId, name, spanType, attributes, startedAt, endedAt, error, input, output
        FROM ${S} WHERE traceId = {t:String}`, { t: traceId });
      for (const x of r) { x.input = JSON.parse(x.input); x.output = JSON.parse(x.output); } // Mastra parseJson on read
      return r;
    },
    check: (v, t) => (v.length === t.spans && v.every(x => typeof x.input === 'string' && typeof x.output === 'string')
      ? '' : `trace ${t.traceId}: got ${v.length} spans, want ${t.spans}`),
  },
  Q5: {
    run: async () => (await rows(`SELECT traceId FROM ${R} WHERE userId = {u:String} ORDER BY startedAt DESC, traceId ASC LIMIT 50`,
      { u: Q5_USER })).map(r => r.traceId),
    check: v => (eq(v, truth.q5_newest50) ? '' : `newest50 mismatch (got ${v.length})`),
  },
  Q6: {
    run: async () => Object.fromEntries((await rows(`SELECT JSONExtractString(attributes, 'model') m,
        sum(JSONExtractUInt(attributes, 'usage', 'inputTokens') + JSONExtractUInt(attributes, 'usage', 'outputTokens')) t
      FROM ${S} WHERE spanType = 'model_generation' AND startedAt >= ${aggFrom} GROUP BY m`, { aggFrom: AGG_FROM }))
      .map(r => [r.m, Number(r.t)])),
    check: v => {
      const want = truth.q6_tokens_by_model;
      const bad = [...new Set([...Object.keys(v), ...Object.keys(want)])].filter(k => v[k] !== want[k]);
      return bad.length ? `mismatch for ${bad.join(',')}: ${JSON.stringify(v)}` : '';
    },
  },
  Q7: {
    run: async () => {
      const r = await rows(`SELECT traceId, count() OVER () total FROM ${R}
        WHERE traceId IN (SELECT traceId FROM ${S} GROUP BY traceId
          HAVING countIf(spanType = 'tool_call' AND error IS NOT NULL) > 0
             AND countIf(spanType = 'model_generation' AND JSONExtractString(attributes, 'model') = {m:String}) > 0)
        ORDER BY startedAt DESC, traceId ASC LIMIT 50`, { m: Q7_MODEL });
      return { count: Number(r[0]?.total ?? 0), newest50: r.map(x => x.traceId) };
    },
    check: v => (v.count !== truth.q7_traces ? `count ${v.count}, want ${truth.q7_traces}`
      : eq(v.newest50, truth.q7_newest50) ? '' : 'newest50 mismatch'),
  },
  Q8: {
    run: async () => Number((await rows(`SELECT count() c FROM ${S}
      WHERE spanType = 'tool_call' AND startedAt >= ${aggFrom} AND ${word('w')}`, { w: pad(COMMON), aggFrom: AGG_FROM }))[0].c),
    check: v => (v === truth.q8_spans ? '' : `got ${v}, want ${truth.q8_spans}`),
  },
};

const median = a => { const s = [...a].sort((x, y) => x - y); const m = s.length >> 1; return s.length % 2 ? s[m] : (s[m - 1] + s[m]) / 2; };
const r2 = x => Math.round(x * 100) / 100;

async function query() {
  const state = JSON.parse(fs.readFileSync(stateFile, 'utf8'));
  const version = (await rows('SELECT version() v'))[0].v;
  const queries = {};
  for (const [id, q] of Object.entries(QUERIES)) {
    const times = [], errs = [];
    try {
      for (let run = 0; run < 8; run++) {
        if (q.perTrace) {
          const per = [];
          for (const t of truth.q4_traces) {
            const t0 = performance.now(); const v = await q.run(t.traceId); per.push(performance.now() - t0);
            const e = q.check(v, t); if (e) errs.push(e);
          }
          times.push(median(per));
        } else {
          const t0 = performance.now(); const v = await q.run(); times.push(performance.now() - t0);
          const e = q.check(v); if (e) errs.push(e);
        }
      }
    } catch (e) { errs.push(`error: ${e.message.slice(0, 300)}`); }
    const notes = ['cold = first run after server restart + new client process; OS file cache not cleared'];
    if (id === 'Q4') notes.push(`value per run = median over ${truth.q4_traces.length} traces; input/output JSON.parse'd in client`);
    if (['Q1', 'Q2', 'Q3', 'Q8'].includes(id)) notes.push(variant === 'mastra'
      ? 'Mastra trace-query text-predicate SQL (normalize + position of padded word) on input OR output'
      : (id === 'Q3' ? 'hasPhrase(input|output) via text index' : 'hasToken(input|output) via text index'));
    if (errs.length) notes.unshift([...new Set(errs)].join('; '));
    queries[id] = { ok: errs.length === 0 && times.length === 8, cold_ms: r2(times[0] ?? 0), warm_ms: times.slice(1).map(r2), note: notes.join('. ') };
    console.log(id, queries[id].ok ? 'ok' : 'FAIL', 'cold', queries[id].cold_ms, 'warm median', r2(median(times.slice(1)) || 0), errs[0] ?? '');
  }
  const settings = [
    `docker clickhouse/clickhouse-server:${version}, --memory 6g (Docker Desktop has 8.3 GB; ClickHouse caps itself at 90% of the cgroup), --ulimit nofile=262144 (ClickHouse docs recommend it).`,
    'Ingest: one streaming INSERT ... SELECT FROM input() FORMAT JSONEachRow over HTTP from the ndjson file, then OPTIMIZE TABLE FINAL on both tables (included in ingest time).',
    `Ingest setting max_insert_block_size_bytes=268402944 (default 0 = no byte cap; needed so 50 KB spans do not form 1M-row blocks).`,
    'Schema: Mastra v-next mastra_span_events (ReplacingMergeTree, PARTITION BY toDate(endedAt), ORDER BY (traceId, endedAt, spanId, dedupeKey), no codecs, no skip indexes) + mastra_trace_roots (ORDER BY (startedAt, traceId, dedupeKey), bloom_filter(traceId)) filled by Mastra\'s MV. disk_bytes counts both tables.',
    'Mapping as Mastra spanRecordToRow: dedupeKey=traceId:spanId, input/output/error JSON-encoded, model+usage in attributes JSON.',
    variant === 'textindex' ? 'textindex: INDEX text(tokenizer = splitByNonAlpha) on input and on output, default granularity; all text-index query settings default.' : 'mastra: no text index.',
    'Queries: no FINAL (data merged by OPTIMIZE FINAL, no duplicate dedupeKeys). Query cache off (default). HTTP compression off in client; send_progress_in_http_headers=1 (10 s) so long ingest/OPTIMIZE requests stay alive.',
  ].join(' ');
  const out = { engine: 'clickhouse', variant, profile, version, settings, ...state, queries };
  const file = path.join(ROOT, 'results', `clickhouse-${variant}-${profile}.json`);
  fs.mkdirSync(path.dirname(file), { recursive: true });
  fs.writeFileSync(file, JSON.stringify(out, null, 1));
  console.log('wrote', file);
}

try { await (phase === 'ingest' ? ingest() : query()); } finally { await ch.close(); }
