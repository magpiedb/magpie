// SQLite + FTS5 (node:sqlite, built into Node 24). One spans table, external-content FTS5 over input and output.
// usage: node bench/sqlite/run.mjs ingest|query <profile> [variant=fts5]
import { DatabaseSync } from 'node:sqlite';
import fs from 'node:fs';
import path from 'node:path';
import readline from 'node:readline';

const [mode, profile = 'dev', variant = 'fts5'] = process.argv.slice(2);
if (variant !== 'fts5') throw new Error(`unknown variant ${variant}`);
const root = path.resolve(import.meta.dirname, '../..');
const dataDir = path.join(root, 'data', profile);
const dbFile = path.join(import.meta.dirname, '.data', `${profile}-${variant}.db`);
const resultFile = path.join(root, 'results', `sqlite-${variant}-${profile}.json`);
const truth = JSON.parse(fs.readFileSync(path.join(dataDir, 'truth.json'), 'utf8'));
const { RARE, COMMON, PHRASE } = truth.needles;
const { AGG_FROM, Q5_USER, Q7_MODEL } = truth.params;
fs.mkdirSync(path.dirname(dbFile), { recursive: true });
const files = [dbFile, `${dbFile}-wal`, `${dbFile}-shm`];
const ms = t0 => Number(process.hrtime.bigint() - t0) / 1e6;

const LOAD_PRAGMAS = ['journal_mode = WAL', 'synchronous = NORMAL', 'cache_size = -262144', 'temp_store = MEMORY'];
const SETTINGS = `node:sqlite (bundled SQLite). Load pragmas: ${LOAD_PRAGMAS.join(', ')} (WAL + NORMAL is durable at checkpoint; 256 MB page cache for index builds; temp b-trees in RAM). ` +
  'Rows inserted in transactions of 5000 with one prepared statement; secondary indexes and FTS built after the load (FTS rebuild + optimize), then wal_checkpoint(TRUNCATE). ' +
  "FTS5 external content (content='spans', content_rowid='id'), tokenize='unicode61' (no stemming; remove_diacritics default). " +
  'Indexes: spans(traceId), spans(userId, startedAt), spans(spanType, startedAt). Query process: default pragmas, read-only open; cold_ms = first run in a new process, OS file cache may be warm. ' +
  'Word = FTS5 MATCH on the quoted token; phrase = FTS5 phrase "a b c" (must be adjacent, in order, inside one column).';

if (mode === 'ingest') {
  for (const f of files) fs.rmSync(f, { force: true });
  const t0 = process.hrtime.bigint();
  const db = new DatabaseSync(dbFile);
  for (const p of LOAD_PRAGMAS) db.exec(`pragma ${p}`);
  db.exec(`create table spans (id integer primary key, traceId text, userId text, spanId text, parentSpanId text, name text,
    spanType text, model text, startedAt integer, endedAt integer, inputTokens integer, outputTokens integer, error text,
    input text, output text)`);
  const cols = ['traceId', 'userId', 'spanId', 'parentSpanId', 'name', 'spanType', 'model', 'startedAt', 'endedAt',
    'inputTokens', 'outputTokens', 'error', 'input', 'output'];
  const ins = db.prepare(`insert into spans (${cols}) values (${cols.map(() => '?')})`);
  // Stream line by line: heavy is 4.8 GB, never held in memory.
  const rl = readline.createInterface({ input: fs.createReadStream(path.join(dataDir, 'spans.ndjson'), { highWaterMark: 8 << 20 }), crlfDelay: Infinity });
  let n = 0;
  db.exec('begin');
  for await (const line of rl) {
    if (!line) continue;
    const o = JSON.parse(line);
    ins.run(...cols.map(c => o[c]));
    if (++n % 5000 === 0) { db.exec('commit'); db.exec('begin'); }
  }
  db.exec('commit');
  db.exec('create index spans_trace on spans(traceId)');
  db.exec('create index spans_user_started on spans(userId, startedAt)');
  db.exec('create index spans_type_started on spans(spanType, startedAt)');
  db.exec(`create virtual table spans_fts using fts5(input, output, content='spans', content_rowid='id', tokenize='unicode61')`);
  db.exec(`insert into spans_fts(spans_fts) values('rebuild')`);
  db.exec(`insert into spans_fts(spans_fts) values('optimize')`);
  db.exec('pragma wal_checkpoint(TRUNCATE)');
  db.close();
  const seconds = ms(t0) / 1000;
  const disk = files.reduce((s, f) => s + (fs.existsSync(f) ? fs.statSync(f).size : 0), 0);
  if (n !== truth.spans) throw new Error(`loaded ${n} spans, truth says ${truth.spans}`);
  fs.writeFileSync(`${dbFile}.ingest.json`, JSON.stringify({ seconds, disk }));
  console.log(JSON.stringify({ engine: 'sqlite', variant, profile, ingest_seconds: +seconds.toFixed(2), disk_GB: +(disk / 1e9).toFixed(3) }));
  process.exit(0);
}

const db = new DatabaseSync(dbFile, { readOnly: true });
const stmts = new Map();
const rows = (sql, params = []) => {
  if (!stmts.has(sql)) stmts.set(sql, db.prepare(sql));
  return stmts.get(sql).all(...params);
};
// FTS5 string: a double-quoted string is one phrase; a single word in quotes is a whole-token match.
const fts = w => `"${w}"`;
const match = 'id in (select rowid from spans_fts where spans_fts match ?)';

const same = (a, b) => JSON.stringify(a) === JSON.stringify(b);
const Q = {
  Q1: () => {
    const [r] = rows('select count(*) n from spans_fts where spans_fts match ?', [fts(RARE)]);
    return [r.n === truth.q1_rare_spans, `count=${r.n}`];
  },
  Q2: () => {
    const r = rows(`select spanId from spans where ${match} order by startedAt desc, spanId limit 50`, [fts(COMMON)]);
    return [same(r.map(x => x.spanId), truth.q2_newest50), `rows=${r.length}`];
  },
  Q3: () => {
    const [r] = rows('select count(*) n from spans_fts where spans_fts match ?', [fts(PHRASE)]);
    return [r.n === truth.q3_phrase_spans, `count=${r.n}`];
  },
  Q4: () => {
    const times = [];
    let ok = true, bytes = 0;
    for (const t of truth.q4_traces) {
      const t0 = process.hrtime.bigint();
      const r = rows('select * from spans where traceId = ?', [t.traceId]);
      for (const x of r) bytes += x.input.length + x.output.length;
      times.push(ms(t0));
      ok &&= r.length === t.spans;
    }
    times.sort((a, b) => a - b);
    return [ok, `payload_chars=${bytes}`, times[times.length >> 1]];
  },
  Q5: () => {
    const r = rows(`select traceId from spans where spanType = 'agent_run' and userId = ? order by startedAt desc, traceId limit 50`, [Q5_USER]);
    return [same(r.map(x => x.traceId), truth.q5_newest50), `rows=${r.length}`];
  },
  Q6: () => {
    const r = rows(`select model, sum(inputTokens + outputTokens) n from spans where spanType = 'model_generation' and startedAt >= ? group by 1`, [AGG_FROM]);
    const got = Object.fromEntries(r.map(x => [x.model, Number(x.n)]));
    return [Object.entries(truth.q6_tokens_by_model).every(([k, v]) => got[k] === v) && r.length === Object.keys(truth.q6_tokens_by_model).length, `groups=${r.length}`];
  },
  Q7: () => {
    const m = `from spans r where r.spanType = 'agent_run'
      and r.traceId in (select traceId from spans where spanType = 'tool_call' and error is not null)
      and r.traceId in (select traceId from spans where spanType = 'model_generation' and model = ?)`;
    const [n] = rows(`select count(*) n ${m}`, [Q7_MODEL]);
    const r = rows(`select r.traceId ${m} order by r.startedAt desc, r.traceId limit 50`, [Q7_MODEL]);
    return [n.n === truth.q7_traces && same(r.map(x => x.traceId), truth.q7_newest50), `count=${n.n}`];
  },
  Q8: () => {
    const [r] = rows(`select count(*) n from spans where ${match} and spanType = 'tool_call' and startedAt >= ?`, [fts(COMMON), AGG_FROM]);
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
    try { res = fn(); } catch (e) { res = [false, `error: ${String(e.message).slice(0, 200)}`]; }
    runs.push(res[2] ?? ms(t0)); // Q4 reports its own per-trace median
    ok &&= res[0];
    note = res[1];
  }
  queries[id] = { ok, cold_ms: +runs[0].toFixed(3), warm_ms: runs.slice(1).map(x => +x.toFixed(3)), note };
  const warm = [...queries[id].warm_ms].sort((a, b) => a - b)[3];
  console.log(id, ok ? 'ok ' : 'FAIL', `cold=${queries[id].cold_ms}ms warm_p50=${warm}ms`, note);
}
const ing = JSON.parse(fs.readFileSync(`${dbFile}.ingest.json`, 'utf8'));
const [{ v }] = rows('select sqlite_version() v');
fs.writeFileSync(resultFile, JSON.stringify({
  engine: 'sqlite', variant, profile, version: `SQLite ${v} (node:sqlite, Node ${process.versions.node})`, settings: SETTINGS,
  ingest_seconds: ing.seconds, ingest_spans_per_sec: Math.round(truth.spans / ing.seconds), disk_bytes: ing.disk, raw_bytes: truth.bytes, queries,
}, null, 1));
