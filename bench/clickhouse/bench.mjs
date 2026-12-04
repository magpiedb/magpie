// ClickHouse harness. usage: node bench/clickhouse/bench.mjs <ingest|query> <profile> <mastra|textindex|textindex-pos>
//   mastra:        Mastra's own schema and mapping, no text index (Mastra's text predicate SQL).
//   textindex:     the same + a text index on input and on output, no positions (as in the first round; kept to compare).
//   textindex-pos: the same tables with typed model/token columns, raw text as String, and text indexes WITH positions
//                  (support_phrase_search = 1, EXPERIMENTAL in 26.10) for hasPhrase (ANU-70).
import fs from 'node:fs';
import path from 'node:path';
import { createClient } from '@clickhouse/client';
import { resultFile, checkQ4Trace, useQ4Ref, fairFields, runtimeFields, checkSettings, exitOnWrong, finishQueries, errorNote } from '../fair.mjs';
import { snapshot, diskFields, variantPaths, restPlan } from '../fair-disk.mjs';

const [phase, profile, variant] = process.argv.slice(2);
const VARIANTS = ['mastra', 'textindex', 'textindex-pos'];
if (!['ingest', 'query'].includes(phase) || !profile || !VARIANTS.includes(variant))
  throw new Error(`usage: bench.mjs <ingest|query> <profile> <${VARIANTS.join('|')}>`);
const POS = variant === 'textindex-pos';

const ROOT = path.resolve(import.meta.dirname, '../..');
const dataDir = path.join(ROOT, 'data', profile);
const ndjson = path.join(dataDir, 'spans.ndjson');
const truth = JSON.parse(fs.readFileSync(path.join(dataDir, 'truth.json'), 'utf8'));
useQ4Ref(dataDir); // the reference of the Q4 value check (bench/q4-ref.mjs)
// The store of this variant (run.sh): lib/ = /var/lib/clickhouse, log/ = /var/log/clickhouse-server. The state file is outside it.
const { store, state: stateFile } = variantPaths(import.meta.dirname);
const DB = 'tracestore';
// Review RB2: the client talks only to the container this run's run.sh launched. No endpoint comes from the environment
// (CH_URL is refused), and before any statement the server must be that container: Docker gives a container the first
// 12 characters of its id as host name, and run.sh passes the id (FAIR_CH_CONTAINER). The first DDL drops a database.
if (process.env.CH_URL) throw new Error('CH_URL is refused: bench/clickhouse connects only to the container its run.sh launched');
const url = 'http://127.0.0.1:18123';
const ourServer = async () => {
  const id = process.env.FAIR_CH_CONTAINER ?? '';
  const [{ h }] = await rows('SELECT hostName() h');
  if (id.length < 12 || h !== id.slice(0, 12)) throw new Error('the ClickHouse server on 127.0.0.1:18123 is not the container this run launched: refused before any DDL');
};

// INGEST_SETTINGS: max_insert_block_size_bytes caps parse blocks by bytes (default 0 = rows only,
// 1M rows of ~50 KB spans would not fit the 6 GB container). Value equals the default min squash size.
const INGEST_SETTINGS = { max_insert_block_size_bytes: '268402944' };

const ch = createClient({ url, database: 'default', request_timeout: 3_600_000, compression: { request: false, response: false },
  clickhouse_settings: { send_progress_in_http_headers: 1, http_headers_progress_interval_ms: '10000', // keeps long ingest HTTP alive
    // Answer caches off on every query (ANU-70). use_query_cache: default false (the query cache,
    // https://clickhouse.com/docs/operations/query-cache); set anyway. use_query_condition_cache: default TRUE since 25.4: it keeps the
    // granule ranges that failed a WHERE and reuses them for the next query (https://clickhouse.com/docs/operations/query-condition-cache).
    // Both exist in 26.10: src/Core/Settings.cpp at v26.10.3.7-stable. Mark, primary-index and text-index token/header/posting caches
    // stay on (data caches).
    use_query_cache: 0, use_query_condition_cache: 0 } });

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
// textindex-pos: typed sums in place of JSON extraction (https://clickhouse.com/docs/concepts/best-practices/select-data-type),
// raw text as String (not JSON-quoted, not Nullable: the text of a span is never null in the contract).
const POS_COLS = COLS.replace('input Nullable(String), output Nullable(String)', 'input String, output String')
  + ',\n  model LowCardinality(Nullable(String)), inputTokens Int64, outputTokens Int64';
if (!POS_COLS.includes('input String, output String')) throw new Error('POS_COLS: the input/output columns were not found');
// Text index (GA since 26.2; https://clickhouse.com/docs/reference/engines/table-engines/mergetree-family/textindexes, source
// docs/.../textindexes.mdx at tag v26.10.3.7-stable). textindex-pos: preprocessor = lower(col) (the docs' way to case-insensitive
// matching; it is applied to the needle of hasToken/hasAnyTokens/hasPhrase too) and support_phrase_search = 1: the index keeps token
// positions (.pos file) and hasPhrase reads exact phrases from it; without it hasPhrase only uses the index as a hint and rechecks
// rows. The docs call it "Experimental ... should only be used for testing"; it needs the MergeTree setting
// allow_experimental_text_index_phrase_search = 1 (src/Storages/MergeTree/MergeTreeSettings.cpp at v26.10.3.7-stable, EXPERIMENTAL).
const TEXT_IDX = variant === 'textindex'
  ? `,\n  INDEX idx_input input TYPE text(tokenizer = splitByNonAlpha),\n  INDEX idx_output output TYPE text(tokenizer = splitByNonAlpha)`
  : POS
    ? `,\n  INDEX idx_input input TYPE text(tokenizer = 'splitByNonAlpha', preprocessor = lower(input), support_phrase_search = 1),
  INDEX idx_output output TYPE text(tokenizer = 'splitByNonAlpha', preprocessor = lower(output), support_phrase_search = 1)`
    : '';
const TCOLS = POS ? POS_COLS : COLS;
const DDL = [
  `DROP DATABASE IF EXISTS ${DB} SYNC`,
  `CREATE DATABASE ${DB}`,
  `CREATE TABLE ${DB}.mastra_span_events (${TCOLS}${TEXT_IDX})
   ENGINE = ReplacingMergeTree PARTITION BY toDate(endedAt) ORDER BY (traceId, endedAt, spanId, dedupeKey)${POS ? '\n   SETTINGS allow_experimental_text_index_phrase_search = 1' : ''}`,
  `CREATE TABLE ${DB}.mastra_trace_roots (${TCOLS},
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
// textindex-pos: the 14 fields as they are; model and tokens in typed columns, input/output/error raw.
const INSERT_POS = `INSERT INTO ${DB}.mastra_span_events
  (dedupeKey, traceId, spanId, parentSpanId, userId, name, spanType, startedAt, endedAt, model, inputTokens, outputTokens, input, output, error)
SELECT concat(traceId, ':', spanId), traceId, spanId, parentSpanId, userId, name, spanType,
  fromUnixTimestamp64Milli(startedAt, 'UTC'), fromUnixTimestamp64Milli(endedAt, 'UTC'), model, inputTokens, outputTokens, input, output, error
FROM input('traceId String, userId String, spanId String, parentSpanId Nullable(String), name String, spanType String,
  model Nullable(String), startedAt Int64, endedAt Int64, inputTokens Int64, outputTokens Int64, error Nullable(String),
  input String, output String')
FORMAT JSONEachRow`;

async function ingest() {
  await ourServer();
  for (const q of DDL) await ch.command({ query: q });
  const t0 = performance.now();
  await ch.exec({ query: POS ? INSERT_POS : INSERT, values: fs.createReadStream(ndjson, { highWaterMark: 8 << 20 }), clickhouse_settings: INGEST_SETTINGS });
  // Merge to one steady state (ReplacingMergeTree dedupe done, every skip index built on final parts).
  for (const t of ['mastra_span_events', 'mastra_trace_roots'])
    await ch.command({ query: `OPTIMIZE TABLE ${DB}.${t} FINAL`, clickhouse_settings: { alter_sync: '2' } });
  const ingest_seconds = (performance.now() - t0) / 1000;
  const parts = await rows(`SELECT table, sum(bytes_on_disk) b, sum(rows) r, count() n FROM system.parts
    WHERE active AND database = '${DB}' GROUP BY table`);
  const idx = await rows(`SELECT table, name, sum(data_compressed_bytes) b FROM system.data_skipping_indices
    WHERE database = '${DB}' GROUP BY table, name`);
  const disk_bytes = parts.reduce((s, p) => s + Number(p.b), 0); // the legacy disk_bytes, as before
  const spanRows = Number(parts.find(p => p.table === 'mastra_span_events')?.r ?? 0);
  if (spanRows !== truth.spans) throw new Error(`ingested ${spanRows} spans, truth says ${truth.spans}`);
  // The rest plan (bench/fair-disk.mjs `rest` measures it with the container stopped, run.sh): L = the active part folders.
  const rest = await loadPlan();
  const state = { ingest_seconds, ingest_spans_per_sec: Math.round(truth.spans / ingest_seconds), disk_bytes,
    raw_bytes: fs.statSync(ndjson).size, parts, skip_indexes: idx, rest, load_pid: process.pid };
  fs.writeFileSync(stateFile, JSON.stringify(state, null, 1));
  console.log(JSON.stringify({ ingest_seconds, disk_bytes }));
}

// ---- Disk (bench/fair-disk.mjs): W and A of the store's one root, L from the catalog ----
// W by kind, paths relative to the store. lib/store/<3>/<uuid>/ holds every table's parts (the server's own system log tables
// too: they are data of this folder) and the Atomic databases' .sql files; data/<db>/<table> and metadata/<db> are symlinks into
// store/ (DatabaseAtomic::tryCreateSymlink), counted once there. Inactive parts that OPTIMIZE left stay in W until
// old_parts_lifetime ends: no regex can tell them, so they count as data.
const RULES = [[/^log\//, 'logs'], [/^lib\/tmp\//, 'temp'], [/\/(detached|delete_tmp_[^/]*)\//, 'trash'], [/\/tmp_[^/]*\//, 'temp'],
  [/^lib\/store\/.*\.sql$/, 'metadata'], [/^lib\/store\//, 'data'], [/^lib\//, 'metadata']];
const LINKS = [['/var/lib/clickhouse', path.join(store, 'lib')]]; // the server writes absolute links (container paths)
const BOUNDARY = 'one root: the store of this variant, lib/ = /var/lib/clickhouse and log/ = /var/log/clickhouse-server (the text logs of the ' +
  "image's config.xml, logger.log and logger.errorlog at v26.10.3.7). Outside on purpose: the image and its config (/etc/clickhouse-server), the container's stdout.";
// L: every regular file under the ACTIVE part folders of the tables of database DB, read by `rest` from the part folders
// of the STOPPED store (bench/fair-disk.mjs activeParts, review TB2), in the same walk as W and A. Only the table folders
// come from the running server (system.tables.data_paths, container paths mapped to the host side of the bind mount):
// a table folder does not move; which of its parts are live is decided at rest.
const loadPlan = async () => {
  const ts = await rows(`SELECT name, data_paths FROM system.tables WHERE database = '${DB}' ORDER BY name`);
  const dirs = ts.flatMap(t => t.data_paths).map(p => {
    if (!p.startsWith('/var/lib/clickhouse/')) throw new Error(`table path outside /var/lib/clickhouse: ${p}`);
    return path.join(store, 'lib', p.slice('/var/lib/clickhouse/'.length));
  });
  if (!dirs.length) throw new Error(`no table folder of database ${DB} in system.tables`);
  return restPlan({ roots: [store], rules: RULES, linkMap: LINKS, boundary: BOUNDARY, published: { mergetree: dirs,
    method: `st_size of every regular file under the active part folders of the ${ts.length} tables of database ${DB} (a part is active unless another part folder contains it, as ClickHouse loads a table), read from the stopped store, each inode once` } });
};

async function rows(query, query_params) {
  const rs = await ch.query({ query, query_params, format: 'JSONEachRow' });
  return rs.json();
}

// ---- Word / phrase predicates ----
// mastra: Mastra has no input/output text search. Its only whole-word matcher is the `text` predicate
// compiler in v-next/trace-query.ts (compileScalarPredicate, type 'text'); we apply that exact SQL to input OR output.
const mastraWords = col => `concat(' ', replaceAll(lowerUTF8(replaceRegexpAll(replaceAll(normalizeUTF8NFC(${col}), 'İ', 'i'), '[^\\\\p{L}\\\\p{M}\\\\p{N}]+', ' ')), 'ς', 'σ'), ' ')`;
const mastraMatch = (p) => `(ifNull(position(${mastraWords('input')}, {${p}:String}) > 0, 0) OR ifNull(position(${mastraWords('output')}, {${p}:String}) > 0, 0))`;
// textindex-pos: hasAnyTokens with a String needle (tokenized and lowercased by the index's tokenizer and preprocessor; the
// docs' token search function: the text index is its primary evaluation path), hasPhrase per field, OR'ed (no phrase across fields).
const word = variant === 'mastra'
  ? p => mastraMatch(p)
  : POS
    ? p => `(hasAnyTokens(input, {${p}:String}) OR hasAnyTokens(output, {${p}:String}))`
    : p => `(hasToken(input, {${p}:String}) OR hasToken(output, {${p}:String}))`;
const phrase = variant === 'mastra'
  ? p => mastraMatch(p)
  : p => `(hasPhrase(input, {${p}:String}) OR hasPhrase(output, {${p}:String}))`;
// Q6/Q7: the model and the tokens. Mastra keeps them in the attributes JSON; textindex-pos in typed columns.
const MODEL = POS ? 'model' : `JSONExtractString(attributes, 'model')`;
const TOKENS = POS ? 'inputTokens + outputTokens' : `JSONExtractUInt(attributes, 'usage', 'inputTokens') + JSONExtractUInt(attributes, 'usage', 'outputTokens')`;
// Q4: DateTime64 comes back as 'YYYY-MM-DD hh:mm:ss.mmm' (UTC column): to ms. Mastra rows: model/usage from attributes (no
// attributes = no usage = 0 tokens, as the source has for non-generation spans), error JSON-decoded. This builds the answer:
// it runs inside the timer (Q4 run), the check only compares.
const utcMs = s => Date.parse(s.replace(' ', 'T') + 'Z');
const toSpan = x => {
  const a = POS ? null : (x.attributes == null ? null : JSON.parse(x.attributes));
  return { traceId: x.traceId, userId: x.userId, spanId: x.spanId, parentSpanId: x.parentSpanId, name: x.name, spanType: x.spanType,
    model: POS ? x.model : (a?.model ?? null), startedAt: utcMs(x.startedAt), endedAt: utcMs(x.endedAt),
    inputTokens: POS ? x.inputTokens : (a?.usage?.inputTokens ?? 0), outputTokens: POS ? x.outputTokens : (a?.usage?.outputTokens ?? 0),
    error: POS || x.error == null ? x.error : JSON.parse(x.error), input: x.input, output: x.output };
};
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
      const r = await rows(`SELECT traceId, userId, spanId, parentSpanId, name, spanType, ${POS ? 'model, inputTokens, outputTokens' : 'attributes'},
        startedAt, endedAt, error, input, output FROM ${S} WHERE traceId = {t:String}`, { t: traceId });
      if (!POS) for (const x of r) { x.input = JSON.parse(x.input); x.output = JSON.parse(x.output); } // Mastra parseJson on read
      return r.map(toSpan); // the 14 fields decoded, inside the timer
    },
    // outside the timer: only the compare of all 14 fields with the source (bench/fair.mjs)
    check: (v, t) => { const [ok, why] = checkQ4Trace(v, t); return ok ? '' : why; },
  },
  Q5: {
    run: async () => (await rows(`SELECT traceId FROM ${R} WHERE userId = {u:String} ORDER BY startedAt DESC, traceId ASC LIMIT 50`,
      { u: Q5_USER })).map(r => r.traceId),
    check: v => (eq(v, truth.q5_newest50) ? '' : `newest50 mismatch (got ${v.length})`),
  },
  Q6: {
    run: async () => Object.fromEntries((await rows(`SELECT ${MODEL} m, sum(${TOKENS}) t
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
             AND countIf(spanType = 'model_generation' AND ${MODEL} = {m:String}) > 0)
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
  if (!process.env.LANE_FILE) throw new Error('LANE_FILE is not set: run bench/clickhouse/run.sh (bench/lane.sh)');
  await ourServer();
  const { rest: _rest, load_pid: _pid, snap: after_load, ...state } = JSON.parse(fs.readFileSync(stateFile, 'utf8'));
  const version = (await rows('SELECT version() v'))[0].v;
  // The answer caches must be off in THIS session before the first timed query: system.settings read with the same client
  // settings as the queries (a Bool setting reads '0'/'1': SettingFieldNumber<bool>::toString, src/Core/SettingsFields.cpp at
  // v26.10.3.7-stable). A mismatch throws: the run fails before timing (bench/fair.mjs checkSettings).
  const eff = checkSettings({ use_query_cache: 0, use_query_condition_cache: 0 },
    Object.fromEntries((await rows(`SELECT name, value FROM system.settings WHERE name IN ('use_query_cache', 'use_query_condition_cache')`)).map(r => [r.name, r.value])),
    'clickhouse system.settings in the query session');
  const mt = Object.fromEntries((await rows(`SELECT name, value FROM system.merge_tree_settings WHERE name IN ('fsync_after_insert', 'fsync_part_directory')`)).map(r => [r.name, r.value]));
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
    } catch (e) { errs.push(errorNote(e)); } // code + hash, never the raw text (bench/fair.mjs)
    const notes = ['cold = first run after server restart + new client process; OS file cache not cleared'];
    if (id === 'Q4') notes.push(`value per run = median over ${truth.q4_traces.length} traces; ${POS ? 'raw text read' : "input/output JSON.parse'd"} in client; every span checked field by field outside the timer`);
    if (['Q1', 'Q2', 'Q3', 'Q8'].includes(id)) notes.push(variant === 'mastra'
      ? 'Mastra trace-query text-predicate SQL (normalize + position of padded word) on input OR output'
      : id === 'Q3' ? `hasPhrase(input) OR hasPhrase(output) via text index${POS ? ' with positions (experimental)' : ' (no positions: index as a hint, rows rechecked)'}`
        : `${POS ? 'hasAnyTokens' : 'hasToken'}(input) OR (output) via text index`);
    if (errs.length) notes.unshift([...new Set(errs)].join('; '));
    queries[id] = { ok: errs.length === 0 && times.length === 8, cold_ms: r2(times[0] ?? 0), warm_ms: times.slice(1).map(r2), note: notes.join('. ') };
    console.log(id, queries[id].ok ? 'ok' : 'FAIL', 'cold', queries[id].cold_ms, 'warm median', r2(median(times.slice(1)) || 0), errs[0] ?? '');
  }
  // The cache counters of the server since its restart: with the two settings at 0 none of them moves, not even a miss (the
  // events are "Only updated for SELECT queries with SETTING use_query_cache = 1" / "use_query_condition_cache = 1":
  // src/Common/ProfileEvents.cpp at v26.10.3.7-stable). A row that is missing in system.events was never counted: 0.
  const EVENTS = ['QueryCacheHits', 'QueryCacheMisses', 'QueryConditionCacheHits', 'QueryConditionCacheMisses'];
  const ev = Object.fromEntries((await rows(`SELECT event, value FROM system.events WHERE event IN (${EVENTS.map(e => `'${e}'`).join(', ')})`)).map(r => [r.event, Number(r.value)]));
  const events = checkSettings(Object.fromEntries(EVENTS.map(e => [e, 0])), Object.fromEntries(EVENTS.map(e => [e, ev[e] ?? 0])), 'clickhouse system.events after the queries');
  const after_queries = snapshot({ phase: 'after-queries', roots: [store], rules: RULES, linkMap: LINKS,
    published: { bytes: null, reason: 'not measured after the queries' }, boundary: BOUNDARY });
  const settings = [
    `docker ${process.env.IMAGE} (CLICKHOUSE_IMAGE overrides; the doc and source links below are for the pin 26.10.3.7), server lane SERVER_MEM=${process.env.SERVER_MEM} SERVER_CPUS=${process.env.SERVER_CPUS} ` +
      '(bench/lane.sh: --memory = --memory-swap, --cpus; what Docker applied is in runtime.container; ClickHouse caps itself at 90% of the cgroup memory), --ulimit nofile=262144 (ClickHouse docs recommend it).',
    'Ingest: one streaming INSERT ... SELECT FROM input() FORMAT JSONEachRow over HTTP from the ndjson file, then OPTIMIZE TABLE FINAL on both tables (included in ingest time).',
    `Ingest setting max_insert_block_size_bytes=268402944 (default 0 = no byte cap; needed so 50 KB spans do not form 1M-row blocks).`,
    'Schema: Mastra v-next mastra_span_events (ReplacingMergeTree, PARTITION BY toDate(endedAt), ORDER BY (traceId, endedAt, spanId, dedupeKey), no codecs, no skip indexes) + mastra_trace_roots (ORDER BY (startedAt, traceId, dedupeKey), bloom_filter(traceId)) filled by Mastra\'s MV. disk_bytes counts both tables.',
    POS ? 'Mapping: dedupeKey=traceId:spanId, the 14 fields as they are (not Mastra spanRecordToRow).' : 'Mapping as Mastra spanRecordToRow: dedupeKey=traceId:spanId, input/output/error JSON-encoded, model+usage in attributes JSON.',
    variant === 'textindex' ? 'textindex: INDEX text(tokenizer = splitByNonAlpha) on input and on output, default granularity; all text-index query settings default.'
      : POS ? 'textindex-pos: the same two tables, but model LowCardinality(Nullable(String)), inputTokens Int64, outputTokens Int64 as typed columns (Q6/Q7 read them, no JSON extraction; attributes stays NULL), ' +
        "input/output String and error raw (not JSON-encoded). INDEX text(tokenizer = 'splitByNonAlpha', preprocessor = lower(col), support_phrase_search = 1) on input and on output, table setting " +
        'allow_experimental_text_index_phrase_search = 1. EXPERIMENTAL: the docs say positions are "experimental and should only be used for testing", the on-disk format may change ' +
        '(https://clickhouse.com/docs/reference/engines/table-engines/mergetree-family/textindexes; checked in the docs and MergeTreeSettings.cpp at tag v26.10.3.7-stable). ' +
        'Word = hasAnyTokens(input, w) OR hasAnyTokens(output, w); phrase = hasPhrase(input, p) OR hasPhrase(output, p), exact reads of the positions.'
      : 'mastra: no text index.',
    'Queries: no FINAL (data merged by OPTIMIZE FINAL, no duplicate dedupeKeys). use_query_cache=0 and use_query_condition_cache=0 on every query (ANU-70; the condition cache is on by default: results before ANU-70 ran with it). ' +
      `Read back in the query session before the first timed query: ${JSON.stringify(eff)}; the four query-cache and condition-cache events stayed 0 (caches_checked). HTTP compression off in client; send_progress_in_http_headers=1 (10 s) so long ingest/OPTIMIZE requests stay alive.`,
  ].join(' ');
  const fair = fairFields({
    durability: 'OS-buffered',
    durability_note: `MergeTree fsync_after_insert=${mt.fsync_after_insert}, fsync_part_directory=${mt.fsync_part_directory} (defaults false: src/Storages/MergeTree/MergeTreeSettings.cpp at v26.10.3.7-stable; ` +
      'https://clickhouse.com/docs/reference/settings/merge-tree-settings): an INSERT returns after its part files are written to the OS, not fsynced; MergeTree has no write-ahead log (the in-memory-part WAL settings are obsolete). ' +
      'In Docker the files are on a virtiofs bind mount of the Linux VM of Docker Desktop.',
    caches_off: 'use_query_cache=0 (query cache, https://clickhouse.com/docs/operations/query-cache) and use_query_condition_cache=0 (query condition cache, https://clickhouse.com/docs/operations/query-condition-cache), ' +
      `sent with every query; both exist in src/Core/Settings.cpp at v26.10.3.7-stable. Read back: ${JSON.stringify(eff)}. Mark, uncompressed, primary-index and text-index (tokens, header, postings) caches stay on: data caches.`,
    caches_checked: { settings_before_queries: eff, events_after_queries: events },
    disk: diskFields([after_load, after_queries], { bytes: state.disk_bytes,
      note: 'sum of bytes_on_disk of the active parts of both tracestore tables in system.parts after OPTIMIZE FINAL (the parts only: no inactive parts, metadata, system tables or logs)' }),
  });
  finishQueries(queries); // every Q1..Q8 has a record and a status (bench/fair.mjs)
  const out = { engine: 'clickhouse', variant, profile, version, settings, ...state, ...fair, ...runtimeFields({ laneFile: process.env.LANE_FILE }), queries };
  const file = resultFile(`clickhouse-${variant}-${profile}.json`);
  fs.writeFileSync(file, JSON.stringify(out, null, 1));
  console.log('wrote', file);
  exitOnWrong(queries);
}

try { await (phase === 'ingest' ? ingest() : query()); } finally { await ch.close(); }
