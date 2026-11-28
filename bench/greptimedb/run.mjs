// GreptimeDB standalone: append-only table, tantivy fulltext index on input/output, COPY FROM json (server side).
// usage: node bench/greptimedb/run.mjs ingest|query <profile> [variant=fulltext]   (server started by run.sh)
import pg from 'pg';
import fs from 'node:fs';
import path from 'node:path';

const [mode, profile = 'dev', variant = 'fulltext'] = process.argv.slice(2);
if (variant !== 'fulltext') throw new Error(`unknown variant ${variant}`);
const MEM = process.env.MEM || '4g';
const root = path.resolve(import.meta.dirname, '../..');
const dataDir = path.join(root, 'data', profile);
const stateFile = path.join(import.meta.dirname, '.data', `${profile}-${variant}.ingest.json`); // written after the disk size is taken
const resultFile = path.join(root, 'results', `greptimedb-${variant}-${profile}.json`);
const truth = JSON.parse(fs.readFileSync(path.join(dataDir, 'truth.json'), 'utf8'));
const { RARE, COMMON, PHRASE } = truth.needles;
const { AGG_FROM, Q5_USER, Q7_MODEL } = truth.params;
const ms = t0 => Number(process.hrtime.bigint() - t0) / 1e6;

const c = new pg.Client({ host: 'localhost', port: 14003, database: 'public' });
await c.connect();
const rows = async sql => (await c.query(sql)).rows;
const q = s => `'${String(s).replace(/'/g, "''")}'`; // values come from truth.json, still escaped
const diskBytes = d => fs.readdirSync(d, { withFileTypes: true }).reduce((n, e) => {
  const p = path.join(d, e.name);
  return n + (e.isDirectory() ? diskBytes(p) : e.isFile() ? fs.statSync(p).size : 0);
}, 0);

if (mode === 'ingest') {
  await c.query('drop table if exists spans');
  const t0 = process.hrtime.bigint();
  // PRIMARY KEY (traceId): rows sort by trace, so Q4 (all spans of a trace) and the trace-level subqueries read few row groups.
  // Inverted index on the low-cardinality filter columns. Quotes: input/output/error/name are reserved words.
  await c.query(`create table spans (
    "traceId" string, "userId" string inverted index, "spanId" string, "parentSpanId" string, "name" string,
    "spanType" string inverted index, model string inverted index, "startedAt" timestamp(3) time index,
    "endedAt" bigint, "inputTokens" bigint, "outputTokens" bigint, "error" string,
    "input" string fulltext index with (analyzer='English', case_sensitive='false', backend='tantivy'),
    "output" string fulltext index with (analyzer='English', case_sensitive='false', backend='tantivy'),
    primary key ("traceId")) with (append_mode='true')`);
  await c.query(`copy spans from '/data/spans.ndjson' with (format='json')`);
  await c.query(`admin flush_table('spans')`);   // memtable -> SST files + indexes
  await c.query(`admin compact_table('spans')`); // merge SSTs
  const seconds = ms(t0) / 1000;
  const [{ n }] = await rows('select count(*) n from spans');
  if (Number(n) !== truth.spans) throw new Error(`loaded ${n} spans, truth says ${truth.spans}`);
  const disk = diskBytes(path.join(import.meta.dirname, '.data'));
  fs.mkdirSync(path.dirname(stateFile), { recursive: true });
  fs.writeFileSync(stateFile, JSON.stringify({ seconds, disk }));
  console.log(JSON.stringify({ engine: 'greptimedb', variant, profile, ingest_seconds: +seconds.toFixed(2), disk_GB: +(disk / 1e9).toFixed(3) }));
  await c.end();
  process.exit(0);
}

const same = (a, b) => JSON.stringify(a) === JSON.stringify(b);
const has = w => `(matches_term("input", ${q(w)}) or matches_term("output", ${q(w)}))`; // whole word, in input OR output
const phrase = p => `(matches("input", ${q(`"${p}"`)}) or matches("output", ${q(`"${p}"`)}))`;
const Q = {
  Q1: async () => {
    const [r] = await rows(`select count(*) n from spans where ${has(RARE)}`);
    return [Number(r.n) === truth.q1_rare_spans, `count=${r.n}`];
  },
  Q2: async () => {
    const r = await rows(`select "spanId" from spans where ${has(COMMON)} order by "startedAt" desc, "spanId" limit 50`);
    return [same(r.map(x => x.spanId), truth.q2_newest50), `rows=${r.length}`];
  },
  Q3: async () => {
    const [r] = await rows(`select count(*) n from spans where ${phrase(PHRASE)}`);
    return [Number(r.n) === truth.q3_phrase_spans, `count=${r.n}`];
  },
  Q4: async () => {
    const times = [];
    let ok = true, bytes = 0;
    for (const t of truth.q4_traces) {
      const t0 = process.hrtime.bigint();
      const r = await rows(`select * from spans where "traceId" = ${q(t.traceId)}`);
      for (const x of r) bytes += x.input.length + x.output.length;
      times.push(ms(t0));
      ok &&= r.length === t.spans;
    }
    times.sort((a, b) => a - b);
    return [ok, `payload_chars=${bytes}`, times[times.length >> 1]];
  },
  Q5: async () => {
    const r = await rows(`select "traceId" from spans where "spanType" = 'agent_run' and "userId" = ${q(Q5_USER)} order by "startedAt" desc, "traceId" limit 50`);
    return [same(r.map(x => x.traceId), truth.q5_newest50), `rows=${r.length}`];
  },
  Q6: async () => {
    const r = await rows(`select model, sum("inputTokens" + "outputTokens") n from spans where "spanType" = 'model_generation' and "startedAt" >= ${AGG_FROM} group by model`);
    const got = Object.fromEntries(r.map(x => [x.model, Number(x.n)]));
    return [Object.entries(truth.q6_tokens_by_model).every(([k, v]) => got[k] === v) && r.length === Object.keys(truth.q6_tokens_by_model).length, `groups=${r.length}`];
  },
  Q7: async () => {
    const m = `from spans r where r."spanType" = 'agent_run'
      and r."traceId" in (select "traceId" from spans where "spanType" = 'tool_call' and "error" is not null)
      and r."traceId" in (select "traceId" from spans where "spanType" = 'model_generation' and model = ${q(Q7_MODEL)})`;
    const [n] = await rows(`select count(*) n ${m}`);
    const r = await rows(`select r."traceId" ${m} order by r."startedAt" desc, r."traceId" limit 50`);
    return [Number(n.n) === truth.q7_traces && same(r.map(x => x.traceId), truth.q7_newest50), `count=${n.n}`];
  },
  Q8: async () => {
    const [r] = await rows(`select count(*) n from spans where ${has(COMMON)} and "spanType" = 'tool_call' and "startedAt" >= ${AGG_FROM}`);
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
  queries[id] = { ok, cold_ms: +runs[0].toFixed(3), warm_ms: runs.slice(1).map(x => +x.toFixed(3)), note };
  const warm = [...queries[id].warm_ms].sort((a, b) => a - b)[3];
  console.log(id, ok ? 'ok ' : 'FAIL', `cold=${queries[id].cold_ms}ms warm_p50=${warm}ms`, note);
}
const ing = JSON.parse(fs.readFileSync(stateFile, 'utf8'));
const [{ version }] = await rows('select version()');
fs.writeFileSync(resultFile, JSON.stringify({
  engine: 'greptimedb', variant, profile, version,
  settings: `Docker greptime/greptimedb:v1.3.1, standalone, --memory ${MEM}, data bind-mounted from bench/greptimedb/.data (Docker Desktop virtiofs), local fs storage (no object store); all other server settings default. ` +
    "storage.copy_root=/data (env GREPTIMEDB_STANDALONE__STORAGE__COPY_ROOT): v1.2+ only allows server-side COPY from local paths below this root, so the read-only dataset mount is the root. region_engine.mito.scan_memory_limit=75% (bench/greptimedb/standalone.toml): the default 25% (1 GiB in a 4 GB container) made every query on heavy data fail with \"Exceeded memory limit\". " +
    "Table: append_mode='true' (no de-dup; a time index + primary key would otherwise merge rows with equal key); startedAt is the TIME INDEX timestamp(3); PRIMARY KEY (traceId) sorts rows by trace for Q4/Q7 " +
    "(not spanId: every row is unique so it would only add index size); inverted index on userId, spanType, model; FULLTEXT INDEX (analyzer English, case_sensitive false, backend tantivy) on input and output. " +
    "Word = matches_term(col, w) on input OR output; phrase = matches(col, '\"a b c\"'). Load: server-side COPY FROM json, then ADMIN flush_table + ADMIN compact_table (inside the timer). " +
    "disk_bytes = sum of file sizes under .data (includes WAL and logs). Queries run after a container restart; cold_ms: OS file cache may be warm.",
  ingest_seconds: ing.seconds, ingest_spans_per_sec: Math.round(truth.spans / ing.seconds), disk_bytes: ing.disk, raw_bytes: truth.bytes, queries,
}, null, 1));
await c.end();
