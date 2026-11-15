// Raw DuckDB: one row per span, no Mastra code. Shows what DuckDB itself can do.
// usage: node bench/duckdb/run.mjs ingest|query <profile> <variant>
//   variants: scan       = word match with a regex over every row (no index)
//             mastratext = the exact text expression Mastra's DuckDB store uses (trace-query.ts:203)
//             fts        = DuckDB's FTS extension (BM25 inverted index)
import { DuckDBInstance } from '@duckdb/node-api';
import fs from 'node:fs';
import path from 'node:path';

const [mode, profile = 'dev', variant = 'scan'] = process.argv.slice(2);
const root = path.resolve(import.meta.dirname, '../..');
const dataDir = path.join(root, 'data', profile);
const dbFile = path.join(import.meta.dirname, '.data', `${profile}-${variant}.duckdb`);
const resultFile = path.join(root, 'results', `duckdb-${variant}-${profile}.json`);
const truth = JSON.parse(fs.readFileSync(path.join(dataDir, 'truth.json'), 'utf8'));
const { RARE, COMMON, PHRASE } = truth.needles;
const { AGG_FROM, Q5_USER, Q7_MODEL } = truth.params;
fs.mkdirSync(path.dirname(dbFile), { recursive: true });

const ms = t0 => Number(process.hrtime.bigint() - t0) / 1e6;

if (mode === 'ingest') {
  for (const f of [dbFile, `${dbFile}.wal`]) fs.rmSync(f, { force: true });
  const db = await DuckDBInstance.create(dbFile);
  const c = await db.connect();
  const t0 = process.hrtime.bigint();
  await c.run(`create table spans as select * from read_json('${path.join(dataDir, 'spans.ndjson')}', format='newline_delimited',
    maximum_object_size=16777216,
    columns={traceId:'VARCHAR', userId:'VARCHAR', spanId:'VARCHAR', parentSpanId:'VARCHAR', name:'VARCHAR', spanType:'VARCHAR',
      model:'VARCHAR', startedAt:'BIGINT', endedAt:'BIGINT', inputTokens:'BIGINT', outputTokens:'BIGINT', error:'VARCHAR',
      input:'VARCHAR', output:'VARCHAR'})`);
  if (variant === 'fts') {
    await c.run('install fts; load fts');
    // stemmer and stopwords off: the SPEC wants exact whole-word matches.
    await c.run(`pragma create_fts_index('spans', 'spanId', 'input', 'output', stemmer='none', stopwords='none')`);
  }
  await c.run('checkpoint');
  c.closeSync();
  const seconds = ms(t0) / 1000;
  const disk = [dbFile, `${dbFile}.wal`].reduce((n, f) => n + (fs.existsSync(f) ? fs.statSync(f).size : 0), 0);
  fs.writeFileSync(`${dbFile}.ingest.json`, JSON.stringify({ seconds, disk }));
  console.log(JSON.stringify({ variant, profile, ingest_seconds: +seconds.toFixed(2), disk_GB: +(disk / 1e9).toFixed(3) }));
  process.exit(0);
}

const db = await DuckDBInstance.create(dbFile, { access_mode: 'READ_ONLY' });
const c = await db.connect();
if (variant === 'fts') await c.run('load fts');
const rows = async (sql, params = []) => (await c.runAndReadAll(sql, params)).getRowObjectsJson();

// A word W matches when W stands between non-letters. Three ways to say it:
const word = {
  scan: (col, w) => `regexp_matches(${col}, '(^|[^a-z])${w}([^a-z]|$)')`,
  mastratext: (col, w) =>
    `contains(' ' || replace(lower(regexp_replace(nfc_normalize(${col}), '[^\\p{L}\\p{M}\\p{N}]+', ' ', 'g')), 'ς', 'σ') || ' ', ' ${w} ')`,
}[variant];
const has = w => `(${word('input', w)} or ${word('output', w)})`;
// FTS gives a set of candidate spanIds (bag of words). Phrase order is checked after, on the candidates only.
const ftsIds = q => `(select spanId from (select spanId, fts_main_spans.match_bm25(spanId, '${q}', conjunctive := 1) s from spans) where s is not null)`;
const where = w => (variant === 'fts' ? `spanId in ${ftsIds(w)}` : has(w));
const phrase =
  variant === 'fts'
    ? `spanId in ${ftsIds(PHRASE)} and (contains(input, '${PHRASE}') or contains(output, '${PHRASE}'))`
    : has(PHRASE);

const same = (a, b) => JSON.stringify(a) === JSON.stringify(b);
const Q = {
  Q1: async () => {
    const [r] = await rows(`select count(*) n from spans where ${where(RARE)}`);
    return [Number(r.n) === truth.q1_rare_spans, `count=${r.n}`];
  },
  Q2: async () => {
    const r = await rows(`select spanId from spans where ${where(COMMON)} order by startedAt desc, spanId limit 50`);
    return [same(r.map(x => x.spanId), truth.q2_newest50), `rows=${r.length}`];
  },
  Q3: async () => {
    const [r] = await rows(`select count(*) n from spans where ${phrase}`);
    return [Number(r.n) === truth.q3_phrase_spans, `count=${r.n}`];
  },
  Q4: async () => {
    const times = [];
    let ok = true, bytes = 0;
    for (const t of truth.q4_traces) {
      const t0 = process.hrtime.bigint();
      const r = await rows('select * from spans where traceId = ?', [t.traceId]);
      for (const x of r) bytes += x.input.length + x.output.length;
      times.push(ms(t0));
      ok &&= r.length === t.spans;
    }
    times.sort((a, b) => a - b);
    return [ok, `payload_chars=${bytes}`, times[times.length >> 1]];
  },
  Q5: async () => {
    const r = await rows(`select traceId from spans where spanType = 'agent_run' and userId = ? order by startedAt desc, traceId limit 50`, [Q5_USER]);
    return [same(r.map(x => x.traceId), truth.q5_newest50), `rows=${r.length}`];
  },
  Q6: async () => {
    const r = await rows(`select model, sum(inputTokens + outputTokens)::bigint n from spans where spanType = 'model_generation' and startedAt >= ${AGG_FROM} group by 1`);
    const got = Object.fromEntries(r.map(x => [x.model, Number(x.n)]));
    return [Object.entries(truth.q6_tokens_by_model).every(([k, v]) => got[k] === v) && r.length === Object.keys(truth.q6_tokens_by_model).length, `groups=${r.length}`];
  },
  Q7: async () => {
    const match = `from spans r where r.spanType = 'agent_run'
      and r.traceId in (select traceId from spans where spanType = 'tool_call' and error is not null)
      and r.traceId in (select traceId from spans where spanType = 'model_generation' and model = '${Q7_MODEL}')`;
    const [n] = await rows(`select count(*) n ${match}`);
    const r = await rows(`select r.traceId ${match} order by r.startedAt desc, r.traceId limit 50`);
    return [Number(n.n) === truth.q7_traces && same(r.map(x => x.traceId), truth.q7_newest50), `count=${n.n}`];
  },
  Q8: async () => {
    const [r] = await rows(`select count(*) n from spans where ${where(COMMON)} and spanType = 'tool_call' and startedAt >= ${AGG_FROM}`);
    return [Number(r.n) === truth.q8_spans, `count=${r.n}`];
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
  queries[id] = { ok, cold_ms: +runs[0].toFixed(2), warm_ms: runs.slice(1).map(x => +x.toFixed(2)), note };
  const warm = [...queries[id].warm_ms].sort((a, b) => a - b)[3];
  console.log(id, ok ? 'ok ' : 'FAIL', `cold=${queries[id].cold_ms}ms warm_p50=${warm}ms`, note);
}
const ing = JSON.parse(fs.readFileSync(`${dbFile}.ingest.json`, 'utf8'));
const [{ v }] = await rows('select version() v');
fs.writeFileSync(resultFile, JSON.stringify({
  engine: 'duckdb', variant, profile, version: v,
  settings: variant === 'fts' ? 'fts extension, stemmer=none, stopwords=none, conjunctive; phrase order re-checked with contains() on candidates' : 'defaults, no index',
  ingest_seconds: ing.seconds, ingest_spans_per_sec: Math.round(truth.spans / ing.seconds), disk_bytes: ing.disk, raw_bytes: truth.bytes, queries,
}, null, 1));
