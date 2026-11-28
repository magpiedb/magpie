// ParadeDB (Postgres + pg_search BM25 index, Tantivy inside). Same table, COPY load and B-trees as bench/postgres; GIN replaced by one bm25 index.
// usage: node bench/paradedb/run.mjs ingest|query <profile> [variant=bm25]   (server started by run.sh)
import pg from 'pg';
import { from as copyFrom } from 'pg-copy-streams';
import fs from 'node:fs';
import path from 'node:path';
import readline from 'node:readline';
import { pipeline } from 'node:stream/promises';

const [mode, profile = 'dev', variant = 'bm25'] = process.argv.slice(2);
if (variant !== 'bm25') throw new Error(`unknown variant ${variant}`);
const root = path.resolve(import.meta.dirname, '../..');
const dataDir = path.join(root, 'data', profile);
const stateFile = path.join(import.meta.dirname, '.data', `${profile}-${variant}.ingest.json`);
const resultFile = path.join(root, 'results', `paradedb-${variant}-${profile}.json`);
const truth = JSON.parse(fs.readFileSync(path.join(dataDir, 'truth.json'), 'utf8'));
const { RARE, COMMON, PHRASE } = truth.needles;
const { AGG_FROM, Q5_USER, Q7_MODEL } = truth.params;
const ms = t0 => Number(process.hrtime.bigint() - t0) / 1e6;

const c = new pg.Client({ host: 'localhost', port: 15433, user: 'postgres', password: 'bench', database: 'postgres' });
await c.connect();
const rows = async (sql, params = []) => (await c.query(sql, params)).rows;

if (mode === 'ingest') {
  await c.query('create extension if not exists pg_search');
  await c.query('drop table if exists spans');
  const t0 = process.hrtime.bigint();
  await c.query(`create table spans (traceId text not null, userId text, spanId text not null, parentSpanId text, name text,
    spanType text not null, model text, startedAt bigint not null, endedAt bigint, inputTokens bigint, outputTokens bigint,
    error text, input text not null, output text not null)`);
  const cols = ['traceId', 'userId', 'spanId', 'parentSpanId', 'name', 'spanType', 'model', 'startedAt', 'endedAt',
    'inputTokens', 'outputTokens', 'error', 'input', 'output'];
  // COPY text format: \N = null; escape backslash, tab, newline, CR.
  const esc = v => (v == null ? '\\N' : String(v).replace(/[\\\t\n\r]/g, ch => ({ '\\': '\\\\', '\t': '\\t', '\n': '\\n', '\r': '\\r' })[ch]));
  const rl = readline.createInterface({ input: fs.createReadStream(path.join(dataDir, 'spans.ndjson'), { highWaterMark: 8 << 20 }), crlfDelay: Infinity });
  let n = 0;
  async function* tsvLines() { // streamed: heavy is 4.8 GB
    for await (const line of rl) {
      if (!line) continue;
      const o = JSON.parse(line);
      n++;
      yield cols.map(k => esc(o[k])).join('\t') + '\n';
    }
  }
  await pipeline(tsvLines, c.query(copyFrom(`copy spans (${cols}) from stdin`)));
  await c.query('create index spans_trace on spans (traceId)');
  await c.query('create index spans_user_started on spans (userId, startedAt)');
  await c.query('create index spans_type_started on spans (spanType, startedAt)');
  // spanId/spanType as pdb.literal (exact, fast field) so ORDER BY / equality / range are answered inside the index; input/output use the default tokenizer (unicode words, lowercase).
  // key_field is a deprecated no-op since 0.26.0, so it is not given.
  await c.query(`create index spans_bm25 on spans using bm25 ((spanId::pdb.literal), input, output, (spanType::pdb.literal), startedAt)`);
  await c.query('vacuum analyze spans');
  await c.query('checkpoint'); // everything flushed to the data files, not only to WAL
  const seconds = ms(t0) / 1000;
  const [{ disk }] = await rows(`select pg_total_relation_size('spans')::bigint disk`);
  if (n !== truth.spans) throw new Error(`loaded ${n} spans, truth says ${truth.spans}`);
  fs.mkdirSync(path.dirname(stateFile), { recursive: true });
  fs.writeFileSync(stateFile, JSON.stringify({ seconds, disk: Number(disk) }));
  console.log(JSON.stringify({ engine: 'paradedb', variant, profile, ingest_seconds: +seconds.toFixed(2), disk_GB: +(disk / 1e9).toFixed(3) }));
  await c.end();
  process.exit(0);
}

const same = (a, b) => JSON.stringify(a) === JSON.stringify(b);
// Word: term query on input OR output (indexed text is lowercased words; needles are lowercase).
// Phrase: pdb.phrase = the words adjacent and in order, inside input or inside output.
const wordOf = w => `(input @@@ pdb.term('${w}') or output @@@ pdb.term('${w}'))`;
const phraseOf = p => { const a = `ARRAY[${p.split(' ').map(x => `'${x}'`)}]`; return `(input @@@ pdb.phrase(${a}) or output @@@ pdb.phrase(${a}))`; };
const Q = {
  Q1: async () => {
    const [r] = await rows(`select count(*)::int n from spans where ${wordOf(RARE)}`);
    return [r.n === truth.q1_rare_spans, `count=${r.n}`];
  },
  Q2: async () => {
    const r = await rows(`select spanId from spans where ${wordOf(COMMON)} order by startedAt desc, spanId limit 50`);
    return [same(r.map(x => x.spanid), truth.q2_newest50), `rows=${r.length}`];
  },
  Q3: async () => {
    const [r] = await rows(`select count(*)::int n from spans where ${phraseOf(PHRASE)}`);
    return [r.n === truth.q3_phrase_spans, `count=${r.n}`];
  },
  Q4: async () => {
    const times = [];
    let ok = true, bytes = 0;
    for (const t of truth.q4_traces) {
      const t0 = process.hrtime.bigint();
      const r = await rows('select * from spans where traceId = $1', [t.traceId]);
      for (const x of r) bytes += x.input.length + x.output.length;
      times.push(ms(t0));
      ok &&= r.length === t.spans;
    }
    times.sort((a, b) => a - b);
    return [ok, `payload_chars=${bytes}`, times[times.length >> 1]];
  },
  Q5: async () => {
    const r = await rows(`select traceId from spans where spanType = 'agent_run' and userId = $1 order by startedAt desc, traceId limit 50`, [Q5_USER]);
    return [same(r.map(x => x.traceid), truth.q5_newest50), `rows=${r.length}`];
  },
  Q6: async () => {
    const r = await rows(`select model, sum(inputTokens + outputTokens)::bigint n from spans where spanType = 'model_generation' and startedAt >= $1 group by 1`, [AGG_FROM]);
    const got = Object.fromEntries(r.map(x => [x.model, Number(x.n)]));
    return [Object.entries(truth.q6_tokens_by_model).every(([k, v]) => got[k] === v) && r.length === Object.keys(truth.q6_tokens_by_model).length, `groups=${r.length}`];
  },
  Q7: async () => {
    const m = `from spans r where r.spanType = 'agent_run'
      and r.traceId in (select traceId from spans where spanType = 'tool_call' and error is not null)
      and r.traceId in (select traceId from spans where spanType = 'model_generation' and model = $1)`;
    const [n] = await rows(`select count(*)::int n ${m}`, [Q7_MODEL]);
    const r = await rows(`select r.traceId ${m} order by r.startedAt desc, r.traceId limit 50`, [Q7_MODEL]);
    return [n.n === truth.q7_traces && same(r.map(x => x.traceid), truth.q7_newest50), `count=${n.n}`];
  },
  Q8: async () => {
    const [r] = await rows(`select count(*)::int n from spans where ${wordOf(COMMON)} and spanType = 'tool_call' and startedAt >= $1`, [AGG_FROM]);
    return [r.n === truth.q8_spans, `count=${r.n}`];
  },
};

const queries = {};
for (const [id, fn] of Object.entries(Q)) {
  const runs = [];
  let ok = true, note = '';
  for (let i = 0; i < 8; i++) {
    const t0 = process.hrtime.bigint();
    let res;
    try { res = await fn(); } catch (e) { res = [false, `error: ${String(e.message).slice(0, 200)}`]; }
    runs.push(res[2] ?? ms(t0)); // Q4 reports its own per-trace median
    ok &&= res[0];
    note = res[1];
  }
  queries[id] = { ok, cold_ms: +runs[0].toFixed(3), warm_ms: runs.slice(1).map(x => +x.toFixed(3)), note };
  const warm = [...queries[id].warm_ms].sort((a, b) => a - b)[3];
  console.log(id, ok ? 'ok ' : 'FAIL', `cold=${queries[id].cold_ms}ms warm_p50=${warm}ms`, note);
}
const ing = JSON.parse(fs.readFileSync(stateFile, 'utf8'));
const [{ version }] = await rows('select version()');
const [{ extversion: pgs }] = await rows(`select extversion from pg_extension where extname = 'pg_search'`);
const conf = await rows(`select name, current_setting(name) v from pg_settings where source not in ('default', 'override', 'client') order by name`);
fs.writeFileSync(resultFile, JSON.stringify({
  engine: 'paradedb', variant, profile, version: `${version} + pg_search ${pgs}`,
  settings: `Docker paradedb/paradedb:0.27.1-pg18 image (pg_search ${pgs}), --memory ${process.env.MEM ?? '4g'}, --shm-size 1g, data bind-mounted from bench/paradedb/.data (Docker Desktop virtiofs). ` +
    `Non-default: ${conf.map(x => `${x.name}=${x.v}`).join(', ')} ` +
    '(same Postgres settings as bench/postgres: shared_buffers 1GB, maintenance_work_mem 1GB, work_mem 64MB, max_wal_size 8GB). ' +
    "Load: COPY FROM STDIN via pg-copy-streams, then the same B-trees as bench/postgres, then ONE bm25 index (spanId::pdb.literal, input, output, spanType::pdb.literal, startedAt; default tokenizer on input/output; key_field is a no-op in 0.27), VACUUM ANALYZE, CHECKPOINT. " +
    "Word = input @@@ pdb.term(w) OR output @@@ pdb.term(w); phrase = pdb.phrase(ARRAY[words]) on input OR output. " +
    'Q8 runs as a ParadeDB Aggregate Scan (count inside the index: word + spanType term + startedAt range). Q1/Q3 are plain count(*) over the bm25 scan. Q2 uses a columnar scan on the index then a Postgres sort (Top-K not used for the 2-column ORDER BY with the spanId tie-break). ' +
    'disk_bytes = pg_total_relation_size (table + TOAST + B-trees + bm25 index). Queries run after a container restart (new server process); cold_ms: OS file cache may be warm.',
  ingest_seconds: ing.seconds, ingest_spans_per_sec: Math.round(truth.spans / ing.seconds), disk_bytes: ing.disk, raw_bytes: truth.bytes, queries,
}, null, 1));
await c.end();
