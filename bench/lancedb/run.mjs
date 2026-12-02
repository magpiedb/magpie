// LanceDB (embedded), one table, one row per span.
// usage: node bench/lancedb/run.mjs ingest|query <profile> [variant]   variants: default
import * as lancedb from '@lancedb/lancedb';
import { Field, Int32, Int64, Schema, Utf8 } from 'apache-arrow';
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import readline from 'node:readline';
import { checkQ4Trace, useQ4Ref, fairFields, pathBytes, resultFile as fairResultFile, exitOnWrong } from '../fair.mjs';

const [mode, profile = 'dev', variant = 'default'] = process.argv.slice(2);
if (variant !== 'default') throw new Error(`unknown variant ${variant}`);
const root = path.resolve(import.meta.dirname, '../..');
const dataDir = path.join(root, 'data', profile);
const dbDir = path.join(import.meta.dirname, '.data', `${profile}-${variant}`);
const tableDir = path.join(dbDir, 'spans.lance');
const ingestFile = `${dbDir}.ingest.json`;
const resultFile = fairResultFile(`lancedb-${variant}-${profile}.json`);
const truth = JSON.parse(fs.readFileSync(path.join(dataDir, 'truth.json'), 'utf8'));
useQ4Ref(dataDir); // the reference of the Q4 value check (bench/q4-ref.mjs)
const { RARE, COMMON, PHRASE } = truth.needles;
const { AGG_FROM, Q5_USER, Q7_MODEL } = truth.params;
// No version call in the Node API: read the package.json of the module this process loaded. Its native binary embeds lance 14.0.2
// (strings of lancedb.darwin-arm64.node; lancedb v0.41.0 Cargo.toml pins lance =14.0.2).
const VERSION = JSON.parse(fs.readFileSync(path.join(path.dirname(fileURLToPath(import.meta.resolve('@lancedb/lancedb'))), '..', 'package.json'), 'utf8')).version;
const ms = t0 => Number(process.hrtime.bigint() - t0) / 1e6;

const str = (n, nullable = false) => new Field(n, new Utf8(), nullable);
const schema = new Schema([
  str('traceId'), str('userId'), str('spanId'), str('parentSpanId', true), str('name'), str('spanType'), str('model', true),
  new Field('startedAt', new Int64(), false), new Field('endedAt', new Int64(), false),
  new Field('inputTokens', new Int32(), false), new Field('outputTokens', new Int32(), false),
  str('error', true), str('input'), str('output'),
]);
// Exact whole words: simple tokenizer (split on non-alphanumerics), lowercase, no stemming, no stop words, positions for phrases.
// maxTokenLength 40 = the documented default, set explicitly (https://docs.lancedb.com/oss/v0-41-0/indexing/fts-index.md): every needle
// is <= 12 bytes and a dropped long word keeps its position, so all answers hold. Magpie keeps words up to 255 bytes: on real text
// LanceDB's index holds fewer words than Magpie's (this favours LanceDB on size, never Magpie).
const FTS = { withPosition: true, baseTokenizer: 'simple', lowercase: true, stem: false, removeStopWords: false, asciiFolding: false, maxTokenLength: 40 };
const SCALAR = { traceId: 'btree', userId: 'bitmap', spanType: 'bitmap', model: 'bitmap', startedAt: 'btree', error: 'bitmap' };
const BATCH_BYTES = 64 << 20, BATCH_ROWS = 50_000;
const SETTINGS = `@lancedb/lancedb ${VERSION} (embedded, local disk). One table, explicit Arrow schema (Utf8 strings, Int64 startedAt/endedAt, Int32 tokens). ` +
  `Ingest: stream ndjson, table.add() per batch (<=${BATCH_BYTES >> 20} MB or ${BATCH_ROWS} rows; Node 0.41 createTable/add cannot take a stream), ` +
  `then optimize({cleanupOlderThan: now, deleteUnverified: true}) to compact fragments and delete superseded versions (non-default: default keeps 7 days, which would double disk_bytes), ` +
  `then FTS index on input and on output ${JSON.stringify(FTS)} (stem/removeStopWords/asciiFolding set explicitly off for exact words), ` +
  `scalar indexes ${JSON.stringify(SCALAR)} (bitmap for <1000 distinct values, btree otherwise, per docs; error added because Q7 filters on it), then optimize() again. ` +
  `maxTokenLength 40 = documented default, set explicitly; FTS blockSize default 128 (256 is the experimental V3 format) (https://docs.lancedb.com/oss/v0-41-0/indexing/fts-index.md). ` +
  `Word = FTS MultiMatchQuery(W, [input, output]); phrase = BooleanQuery SHOULD of a field-specific PhraseQuery per column (a phrase cannot cross fields); ` +
  `FTS limit k = countRows() so every match is returned (FTS is BM25 top-k only; the docs show no count or all-matches API: https://docs.lancedb.com/oss/v0-41-0/search/full-text-search.md). ` +
  `So Q1/Q3/Q8 count by fetching every ranked match, and Q2 sorts all ranked matches in the engine: no native count path over FTS exists in 0.41 Node. ` +
  `SQL contains_tokens() was NOT used: lance-index 14.0.2 (scalar/inverted.rs can_accelerate_queries) uses the FTS index for it only when max_token_length is None, ` +
  `and the Node 0.41 binding cannot set None (nodejs/src/index.rs: a missing value keeps the default Some(40)), so it is a full scan. ` +
  `Q6 not supported (no grouped sum in the OSS Node query API: the only way is to read every span's tokens into JS). Q7 client_side: 3 engine calls, set intersection in JS. ` +
  `Durability: OS-buffered (see durability_note). disk_bytes = du -sk of the table directory (allocated blocks).`;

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
  for (const i of await tbl.listIndices()) {
    const st = await tbl.indexStats(i.name);
    if (st.numUnindexedRows !== 0) throw new Error(`index ${i.name}: ${st.numUnindexedRows} rows not indexed`);
  }
  // live = stats().totalBytes: data + index files of the current version, read from the manifest (TableStatistics in the 0.41 typings);
  // store = file lengths of the whole table directory (plus manifests, transaction files; old versions were cleaned up above).
  const live = stats.totalBytes, store = pathBytes(tableDir);
  fs.writeFileSync(ingestFile, JSON.stringify({ seconds, disk, live, store, adds, fragments: stats.fragmentStats.numFragments, indices }));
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
    return [n === truth.q1_rare_spans, `FTS MultiMatch input|output, k=rows: the count is the length of the list of every ranked match (no count API over FTS); count=${n} want ${truth.q1_rare_spans}`];
  },
  Q2: async () => {
    // Sort in engine over ALL matches (k=rows), take the first 50 in the client.
    const r = (await (await all(word(COMMON), null, ['spanId', 'startedAt'])).orderBy(newest('spanId')).toArray()).slice(0, 50);
    return [same(ids(r, 'spanId'), truth.q2_newest50), `FTS k=rows (every ranked match) + engine orderBy, first 50 in client; rows=${r.length}`];
  },
  Q3: async () => {
    // PhraseQuery takes one column: BooleanQuery SHOULD(phrase on input, phrase on output) = OR in one query.
    const n = (await (await all(phrase(PHRASE), null, [])).toArray()).length;
    return [n === truth.q3_phrase_spans, `FTS field-specific PhraseQuery (positions) per column, k=rows: count = length of every ranked match (no count API over FTS); count=${n} want ${truth.q3_phrase_spans}`];
  },
  Q4: async () => {
    const times = [], got = [];
    let chars = 0;
    for (const t of truth.q4_traces) {
      const t0 = process.hrtime.bigint();
      const r = await tbl.query().where(`traceId = ${q(t.traceId)}`).toArray();
      for (const x of r) chars += x.input.length + x.output.length;
      times.push(ms(t0));
      got.push(r);
    }
    // Strong check (bench/fair.mjs), outside every timed interval.
    const bad = truth.q4_traces.map((t, i) => checkQ4Trace(got[i], t)).find(([ok]) => !ok);
    times.sort((a, b) => a - b);
    return [!bad, bad ? bad[1] : `median ms over ${truth.q4_traces.length} traces, all columns; every span checked: all 14 values equal to its data line in q4-ref.ndjson, outside the timed part; payload_chars=${chars}`, times[times.length >> 1]];
  },
  Q5: async () => {
    // startedAt must be in select: orderBy+limit without it fails in 0.41 ("TakeExec requires ... _rowid").
    const r = await tbl.query().where(`spanType = 'agent_run' AND userId = ${q(Q5_USER)}`).select(['traceId', 'startedAt'])
      .orderBy(newest('traceId')).limit(50).toArray();
    return [same(ids(r, 'traceId'), truth.q5_newest50), `rows=${r.length}`];
  },
  // Q6: the OSS Node query API has filter/select/orderBy/limit, no GROUP BY or SUM (docs: https://docs.lancedb.com/oss/v0-41-0/indexing/scalar-index.md,
  // SQL is Enterprise only: https://docs.lancedb.com/oss/v0-41-0/basics/sql.md). The only way is to read the tokens of every qualifying span into
  // JS and sum there: SPEC "Rules" calls that not supported (the harness must not read the spans themselves to compute an answer).
  Q6: null,
  Q7: async () => {
    // No joins: 3 queries. A = traces with a failed tool_call; B = A ∩ traces with a Q7_MODEL generation (A pushed as IN list);
    // count = |B|; newest 50 roots among B sorted in engine.
    const a = [...new Set(ids(await tbl.query().where(`spanType = 'tool_call' AND error IS NOT NULL`).select(['traceId']).toArray(), 'traceId'))];
    const b = a.length ? [...new Set(ids(await tbl.query().where(`spanType = 'model_generation' AND model = ${q(Q7_MODEL)} AND traceId IN ${inList(a)}`).select(['traceId']).toArray(), 'traceId'))] : [];
    const r = b.length ? await tbl.query().where(`spanType = 'agent_run' AND traceId IN ${inList(b)}`).select(['traceId', 'startedAt'])
      .orderBy(newest('traceId')).limit(50).toArray() : [];
    return [b.length === truth.q7_traces && same(ids(r, 'traceId'), truth.q7_newest50),
      `client_side: 3 engine calls (traceIds of failed tool_call spans; traceIds of Q7_MODEL generations IN that list; the newest 50 roots IN the result, sorted in the engine), distinct sets and the count in JS; count=${b.length} want ${truth.q7_traces}`];
  },
  Q8: async () => {
    // Filters are an index prefilter on the FTS search (plan: ScalarIndexQuery on spanType bitmap + startedAt btree).
    const n = (await (await all(word(COMMON), `spanType = 'tool_call' AND startedAt >= ${AGG_FROM}`, [])).toArray()).length;
    return [n === truth.q8_spans, `FTS + index prefilter, k=rows: count = length of every ranked match (no count API over FTS); count=${n} want ${truth.q8_spans}`];
  },
};

const median = xs => [...xs].sort((a, b) => a - b)[xs.length >> 1];
const r2 = x => +x.toFixed(2);
const queries = {};
for (const [id, fn] of Object.entries(Q)) {
  if (!fn) {
    queries[id] = { ok: false, cold_ms: null, warm_ms: [], note: 'not supported: LanceDB OSS 0.41 Node has no grouped sum (query API: filter, select, orderBy, limit; SQL is Enterprise only). Summing in the harness would read every model_generation span (model, inputTokens, outputTokens) into JS: SPEC Rules call that not supported.' };
    console.log(id, 'n/a', queries[id].note);
    continue;
  }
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
  queries[id] = { ok, cold_ms: r2(runs[0]), warm_ms: runs.slice(1).map(r2), median_warm_ms: r2(median(runs.slice(1))), note, ...(id === 'Q7' ? { client_side: true } : {}) };
  console.log(id, ok ? 'ok ' : 'FAIL', `cold=${queries[id].cold_ms}ms warm_p50=${queries[id].median_warm_ms}ms`, note);
}
const ing = JSON.parse(fs.readFileSync(ingestFile, 'utf8'));
fs.writeFileSync(resultFile, JSON.stringify({
  engine: 'lancedb', variant, profile, version: VERSION, settings: SETTINGS,
  ingest_seconds: ing.seconds, ingest_spans_per_sec: Math.round(truth.spans / ing.seconds), disk_bytes: ing.disk, raw_bytes: truth.bytes,
  ...fairFields({
    durability: 'OS-buffered',
    durability_note: 'table.add() returns after an atomic commit of a new table version (https://docs.lancedb.com/oss/v0-41-0/basics/guarantees.md); the docs say nothing about fsync. ' +
      'Source of the pinned lance 14.0.2: lance-io/src/object_store/providers/local.rs builds object_store LocalFileSystem::new(), whose fsync flag is false (object_store 0.14.2 src/local.rs: ' +
      '"if true, fsync written files ..."; set only by with_fsync, never called by lance); lance-io/src/object_writer.rs LocalWriter writes a temp file and renames it; no sync_all/sync_data in lance, lance-io, lance-table, lance-file, lance-index 14.0.2. ' +
      'So an acknowledged write survives a crash of the process, not of the machine. No setting to turn fsync on was found in the 0.41 Node API.',
    caches_off: 'nothing to turn off: no answer or intermediate-result cache in LanceDB OSS 0.41 Embedded (none in the docs or in the Node typings; connect() has only the deprecated indexCacheSize). ' +
      'The session index and metadata caches stay on (warm runs), as for every engine.',
    disk_live_bytes: ing.live, disk_store_bytes: ing.store,
    disk_note: 'live = table.stats().totalBytes after the load: data and index files of the current version, read from the manifest (file lengths). ' +
      'store = file lengths of the whole table directory (live + manifests, transaction files); old versions were removed by optimize({cleanupOlderThan: now}) in the load, so no history is kept. ' +
      'disk_bytes (old number) = du -sk of the table directory, allocated blocks.',
  }),
  adds: ing.adds, fragments: ing.fragments, indices: ing.indices, queries,
}, null, 1));
console.log('wrote', resultFile);
// A wrong answer exits 1 (after the result file); "not supported" is a finding, not a failure (as bench/magpie/src/main.rs).
exitOnWrong(queries);
