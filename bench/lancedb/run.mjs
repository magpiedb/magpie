// LanceDB (embedded), one table, one row per span.
// usage: node bench/lancedb/run.mjs ingest|query <profile> [variant]   variants: default
import * as lancedb from '@lancedb/lancedb';
import { Field, Int32, Int64, Schema, Utf8 } from 'apache-arrow';
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import readline from 'node:readline';

const [mode, profile = 'dev', variant = 'default'] = process.argv.slice(2);
if (variant !== 'default') throw new Error(`unknown variant ${variant}`);
const root = path.resolve(import.meta.dirname, '../..');
const dataDir = path.join(root, 'data', profile);
const dbDir = path.join(import.meta.dirname, '.data', `${profile}-${variant}`);
const tableDir = path.join(dbDir, 'spans.lance');
const ingestFile = `${dbDir}.ingest.json`;
const resultFile = path.join(root, 'results', `lancedb-${variant}-${profile}.json`);
const truth = JSON.parse(fs.readFileSync(path.join(dataDir, 'truth.json'), 'utf8'));
const { RARE, COMMON, PHRASE } = truth.needles;
const { AGG_FROM, Q5_USER, Q7_MODEL } = truth.params;
const VERSION = JSON.parse(fs.readFileSync(path.join(root, 'node_modules/@lancedb/lancedb/package.json'), 'utf8')).version;
const ms = t0 => Number(process.hrtime.bigint() - t0) / 1e6;

const str = (n, nullable = false) => new Field(n, new Utf8(), nullable);
const schema = new Schema([
  str('traceId'), str('userId'), str('spanId'), str('parentSpanId', true), str('name'), str('spanType'), str('model', true),
  new Field('startedAt', new Int64(), false), new Field('endedAt', new Int64(), false),
  new Field('inputTokens', new Int32(), false), new Field('outputTokens', new Int32(), false),
  str('error', true), str('input'), str('output'),
]);
// Exact whole words: simple tokenizer (split on non-alphanumerics), lowercase, no stemming, no stop words, positions for phrases.
const FTS = { withPosition: true, baseTokenizer: 'simple', lowercase: true, stem: false, removeStopWords: false, asciiFolding: false };
const SCALAR = { traceId: 'btree', userId: 'bitmap', spanType: 'bitmap', model: 'bitmap', startedAt: 'btree', error: 'bitmap' };
const BATCH_BYTES = 64 << 20, BATCH_ROWS = 50_000;
const SETTINGS = `@lancedb/lancedb ${VERSION} (embedded, local disk). One table, explicit Arrow schema (Utf8 strings, Int64 startedAt/endedAt, Int32 tokens). ` +
  `Ingest: stream ndjson, table.add() per batch (<=${BATCH_BYTES >> 20} MB or ${BATCH_ROWS} rows; Node 0.41 createTable/add cannot take a stream), ` +
  `then optimize({cleanupOlderThan: now, deleteUnverified: true}) to compact fragments and delete superseded versions (non-default: default keeps 7 days, which would double disk_bytes), ` +
  `then FTS index on input and on output ${JSON.stringify(FTS)} (stem/removeStopWords/asciiFolding set explicitly off for exact words), ` +
  `scalar indexes ${JSON.stringify(SCALAR)} (bitmap for <1000 distinct values, btree otherwise, per docs; error added because Q7 filters on it), then optimize() again. ` +
  `Word = FTS MultiMatchQuery(W, [input, output]); phrase = BooleanQuery SHOULD of PhraseQuery per column; FTS limit k = countRows() so every match is returned (FTS is top-k only, default 10). ` +
  `SQL contains_tokens() was NOT used: in 0.41 its plan is a full scan of input/output (no index use). ` +
  `disk_bytes = du of the table directory.`;

if (mode === 'ingest') {
  fs.rmSync(dbDir, { recursive: true, force: true });
  fs.mkdirSync(dbDir, { recursive: true });
  const t0 = process.hrtime.bigint();
  const db = await lancedb.connect(dbDir);
  const tbl = await db.createEmptyTable('spans', schema);
  let rows = [], bytes = 0, n = 0, adds = 0;
  const flush = async () => {
    if (!rows.length) return;
    await tbl.add(lancedb.makeArrowTable(rows, { schema }));
    n += rows.length; adds++; rows = []; bytes = 0;
  };
  const rl = readline.createInterface({ input: fs.createReadStream(path.join(dataDir, 'spans.ndjson'), { highWaterMark: 8 << 20 }), crlfDelay: Infinity });
  for await (const line of rl) {
    if (!line) continue;
    const r = JSON.parse(line);
    r.startedAt = BigInt(r.startedAt); r.endedAt = BigInt(r.endedAt);
    rows.push(r); bytes += line.length;
    if (bytes >= BATCH_BYTES || rows.length >= BATCH_ROWS) await flush();
  }
  await flush();
  const cleanup = { cleanupOlderThan: new Date(), deleteUnverified: true };
  await tbl.optimize(cleanup);
  for (const c of ['input', 'output']) await tbl.createIndex(c, { config: lancedb.Index.fts(FTS) });
  for (const [c, kind] of Object.entries(SCALAR)) await tbl.createIndex(c, { config: lancedb.Index[kind]() });
  await tbl.optimize({ cleanupOlderThan: new Date(), deleteUnverified: true });
  const seconds = ms(t0) / 1000;
  if (n !== truth.spans || (await tbl.countRows()) !== truth.spans) throw new Error(`row count ${n} != ${truth.spans}`);
  const disk = Number(execFileSync('du', ['-sk', tableDir], { encoding: 'utf8' }).split('\t')[0]) * 1024;
  const stats = await tbl.stats();
  const indices = (await tbl.listIndices()).map(i => `${i.name}:${i.indexType}`);
  fs.writeFileSync(ingestFile, JSON.stringify({ seconds, disk, adds, fragments: stats.fragmentStats.numFragments, indices }));
  console.log(JSON.stringify({ variant, profile, ingest_seconds: +seconds.toFixed(2), disk_GB: +(disk / 1e9).toFixed(3), adds, fragments: stats.fragmentStats.numFragments, indices }));
  process.exit(0);
}

const db = await lancedb.connect(dbDir);
const tbl = await db.openTable('spans');
const q = s => `'${s.replaceAll("'", "''")}'`;
const ids = (r, k) => r.map(x => x[k]);
const same = (a, b) => JSON.stringify(a) === JSON.stringify(b);
const newest = k => [{ columnName: 'startedAt', ascending: false }, { columnName: k, ascending: true }];
const inList = xs => `(${xs.map(q).join(', ')})`;
// FTS is top-k by BM25 (default k=10) and has no count API. For exact counts / full sorts, k = table row count
// (countRows() is a metadata read, timed inside each query). `limit` cuts by score BEFORE orderBy, so k must cover all matches.
const all = async (query, where, cols) => {
  let x = tbl.query().fullTextSearch(query).select([...cols, '_score']).limit(await tbl.countRows());
  return where ? x.where(where) : x;
};
const word = w => new lancedb.MultiMatchQuery(w, ['input', 'output']); // OR over both columns, one query
const phrase = p => new lancedb.BooleanQuery([[lancedb.Occur.Should, new lancedb.PhraseQuery(p, 'input')], [lancedb.Occur.Should, new lancedb.PhraseQuery(p, 'output')]]);

const Q = {
  Q1: async () => {
    const n = (await (await all(word(RARE), null, [])).toArray()).length;
    return [n === truth.q1_rare_spans, `FTS MultiMatch input|output, k=rows; count=${n} want ${truth.q1_rare_spans}`];
  },
  Q2: async () => {
    // Sort in engine over ALL matches (k=rows), take the first 50 in the client.
    const r = (await (await all(word(COMMON), null, ['spanId', 'startedAt'])).orderBy(newest('spanId')).toArray()).slice(0, 50);
    return [same(ids(r, 'spanId'), truth.q2_newest50), `FTS k=rows + engine orderBy, first 50 in client; rows=${r.length}`];
  },
  Q3: async () => {
    // PhraseQuery takes one column: BooleanQuery SHOULD(phrase on input, phrase on output) = OR in one query.
    const n = (await (await all(phrase(PHRASE), null, [])).toArray()).length;
    return [n === truth.q3_phrase_spans, `FTS PhraseQuery (positions), k=rows; count=${n} want ${truth.q3_phrase_spans}`];
  },
  Q4: async () => {
    const times = [];
    let ok = true, chars = 0;
    for (const t of truth.q4_traces) {
      const t0 = process.hrtime.bigint();
      const r = await tbl.query().where(`traceId = ${q(t.traceId)}`).toArray();
      for (const x of r) chars += x.input.length + x.output.length;
      times.push(ms(t0));
      ok &&= r.length === t.spans;
    }
    times.sort((a, b) => a - b);
    return [ok, `median ms over ${truth.q4_traces.length} traces, all columns; payload_chars=${chars}`, times[times.length >> 1]];
  },
  Q5: async () => {
    // startedAt must be in select: orderBy+limit without it fails in 0.41 ("TakeExec requires ... _rowid").
    const r = await tbl.query().where(`spanType = 'agent_run' AND userId = ${q(Q5_USER)}`).select(['traceId', 'startedAt'])
      .orderBy(newest('traceId')).limit(50).toArray();
    return [same(ids(r, 'traceId'), truth.q5_newest50), `rows=${r.length}`];
  },
  Q6: async () => {
    // No GROUP BY / SUM in the LanceDB query API: filter in engine, stream 3 small columns, sum in the client.
    const got = {};
    let groups = 0;
    for await (const b of tbl.query().where(`spanType = 'model_generation' AND startedAt >= ${AGG_FROM}`).select(['model', 'inputTokens', 'outputTokens'])) {
      const m = b.getChild('model'), i = b.getChild('inputTokens'), o = b.getChild('outputTokens');
      for (let k = 0; k < b.numRows; k++) {
        const key = m.get(k);
        if (!(key in got)) { got[key] = 0; groups++; }
        got[key] += i.get(k) + o.get(k);
      }
    }
    const want = truth.q6_tokens_by_model;
    return [groups === Object.keys(want).length && Object.entries(want).every(([k, v]) => got[k] === v), `client-side sum; groups=${groups}`];
  },
  Q7: async () => {
    // No joins: 3 queries. A = traces with a failed tool_call; B = A ∩ traces with a Q7_MODEL generation (A pushed as IN list);
    // count = |B|; newest 50 roots among B sorted in engine.
    const a = [...new Set(ids(await tbl.query().where(`spanType = 'tool_call' AND error IS NOT NULL`).select(['traceId']).toArray(), 'traceId'))];
    const b = a.length ? [...new Set(ids(await tbl.query().where(`spanType = 'model_generation' AND model = ${q(Q7_MODEL)} AND traceId IN ${inList(a)}`).select(['traceId']).toArray(), 'traceId'))] : [];
    const r = b.length ? await tbl.query().where(`spanType = 'agent_run' AND traceId IN ${inList(b)}`).select(['traceId', 'startedAt'])
      .orderBy(newest('traceId')).limit(50).toArray() : [];
    return [b.length === truth.q7_traces && same(ids(r, 'traceId'), truth.q7_newest50), `3 queries, client set ops; count=${b.length} want ${truth.q7_traces}`];
  },
  Q8: async () => {
    // Filters are an index prefilter on the FTS search (plan: ScalarIndexQuery on spanType bitmap + startedAt btree).
    const n = (await (await all(word(COMMON), `spanType = 'tool_call' AND startedAt >= ${AGG_FROM}`, [])).toArray()).length;
    return [n === truth.q8_spans, `FTS + prefilter, k=rows; count=${n} want ${truth.q8_spans}`];
  },
};

const median = xs => [...xs].sort((a, b) => a - b)[xs.length >> 1];
const r2 = x => +x.toFixed(2);
const queries = {};
for (const [id, fn] of Object.entries(Q)) {
  const runs = [];
  let ok = true, note = '';
  for (let i = 0; i < 8; i++) {
    const t0 = process.hrtime.bigint();
    let res;
    try { res = await fn(); } catch (e) { res = [false, `error: ${String(e.message).slice(0, 300)}`]; }
    runs.push(res[2] ?? ms(t0)); // Q4 reports its own per-trace median
    if (!res[0]) { ok = false; note = res[1]; } else if (ok) note = res[1];
  }
  note += '. cold = 1st run in a new process, OS cache may be warm';
  queries[id] = { ok, cold_ms: r2(runs[0]), warm_ms: runs.slice(1).map(r2), median_warm_ms: r2(median(runs.slice(1))), note };
  console.log(id, ok ? 'ok ' : 'FAIL', `cold=${queries[id].cold_ms}ms warm_p50=${queries[id].median_warm_ms}ms`, note);
}
const ing = JSON.parse(fs.readFileSync(ingestFile, 'utf8'));
fs.mkdirSync(path.dirname(resultFile), { recursive: true });
fs.writeFileSync(resultFile, JSON.stringify({
  engine: 'lancedb', variant, profile, version: VERSION, settings: SETTINGS,
  ingest_seconds: ing.seconds, ingest_spans_per_sec: Math.round(truth.spans / ing.seconds), disk_bytes: ing.disk, raw_bytes: truth.bytes,
  adds: ing.adds, fragments: ing.fragments, indices: ing.indices, queries,
}, null, 1));
