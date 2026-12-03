// ParadeDB (Postgres + pg_search BM25 index, Tantivy inside). Same table, COPY load and B-trees as bench/postgres; GIN replaced by one bm25 index
// that also holds every column the filters, sums, sorts and joins of Q2, Q5..Q8 use, so they can run inside the index.
// usage: node bench/paradedb/run.mjs ingest|query <profile> [variant=bm25]   (server started by run.sh)
// Docs below are for pg_search 0.27.1 (the image tag in run.sh); each link is the page of that version's docs folder
// (https://github.com/paradedb/paradedb/tree/v0.27.1/docs), as published on paradedb.com.
import pg from 'pg';
import { from as copyFrom } from 'pg-copy-streams';
import fs from 'node:fs';
import path from 'node:path';
import readline from 'node:readline';
import { pipeline } from 'node:stream/promises';
import { resultFile as fairResultFile, errorNote, runQueries, sameSums, checkQ4Trace, useQ4Ref, fairFields, runtimeFields, exitOnWrong } from '../fair.mjs';
import { diskFields, variantPaths } from '../fair-disk.mjs';
import { pgSnapshot } from '../postgres/disk.mjs'; // one disk rule for both Postgres harnesses

const [mode, profile = 'dev', variant = 'bm25'] = process.argv.slice(2);
if (variant !== 'bm25') throw new Error(`unknown variant ${variant}`);
const root = path.resolve(import.meta.dirname, '../..');
const dataDir = path.join(root, 'data', profile);
// The store root (run.sh mounts it at /var/lib/postgresql); the state and lane files are next to it, outside it.
const { store, state: stateFile, lane } = variantPaths(import.meta.dirname, profile, variant);
const resultFile = fairResultFile(`paradedb-${variant}-${profile}.json`);
const truth = JSON.parse(fs.readFileSync(path.join(dataDir, 'truth.json'), 'utf8'));
useQ4Ref(dataDir); // the reference of the Q4 value check (bench/q4-ref.mjs)
const { RARE, COMMON, PHRASE } = truth.needles;
const { AGG_FROM, Q5_USER, Q7_MODEL } = truth.params;
const ms = t0 => Number(process.hrtime.bigint() - t0) / 1e6;
const cols = ['traceId', 'userId', 'spanId', 'parentSpanId', 'name', 'spanType', 'model', 'startedAt', 'endedAt',
  'inputTokens', 'outputTokens', 'error', 'input', 'output'];

const c = new pg.Client({ host: 'localhost', port: 15433, user: 'postgres', password: 'bench', database: 'postgres' });
await c.connect();
const rows = async (sql, params = []) => (await c.query(sql, params)).rows;

// The bm25 index:
// - ids and dimensions as pdb.literal: exact string, columnar by default, so equality filters, GROUP BY, ORDER BY and join keys run in the
//   index (https://www.paradedb.com/docs/reference/tokenizers/available-tokenizers/literal, .../filtering/indexed, .../indexing/columnar).
// - bigint columns: columnar by default ("all non-text and non-JSON columns", .../indexing/columnar).
// - input/output as pdb.simple: split on every non-alphanumeric character, lowercase, no stemmer, no stop words, positions kept (phrases work);
//   not columnar (the default for tokenized text), so the big text is not stored a second time
//   (https://www.paradedb.com/docs/reference/tokenizers/available-tokenizers/simple, .../indexing/columnar).
// key_field is a no-op since 0.26.0, so it is not given.
const INDEX = `create index spans_bm25 on spans using bm25 ((spanId::pdb.literal), (traceId::pdb.literal), (userId::pdb.literal),
  (spanType::pdb.literal), (model::pdb.literal), (error::pdb.literal), (input::pdb.simple), (output::pdb.simple),
  startedAt, inputTokens, outputTokens)`;

// L = pg_total_relation_size('spans'): heap, TOAST, the B-trees and the bm25 index (bench/postgres/disk.mjs). The bm25
// index alone (pg_relation_size, main fork) is recorded as a cross-check, never added again. That pg_search 0.27.1 keeps
// all of its index in that relation's files is not checked here (OPEN): W of the whole PGDATA counts every file anyway.
const snapshotAt = async phase => {
  const [{ b }] = await rows(`select pg_relation_size('spans_bm25')::bigint b`);
  return pgSnapshot(rows, { store, phase, crossCheck: { bm25_index_pg_relation_size: Number(b) } });
};

if (mode === 'ingest') {
  await c.query('create extension if not exists pg_search');
  await c.query('drop table if exists spans');
  const t0 = process.hrtime.bigint();
  await c.query(`create table spans (traceId text not null, userId text, spanId text not null, parentSpanId text, name text,
    spanType text not null, model text, startedAt bigint not null, endedAt bigint, inputTokens bigint, outputTokens bigint,
    error text, input text not null, output text not null)`);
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
  await c.query('create index spans_trace on spans (traceId)'); // Q4: select * where traceId = $1 (no search operator: a Postgres scan)
  await c.query('create index spans_user_started on spans (userId, startedAt)');
  await c.query('create index spans_type_started on spans (spanType, startedAt)');
  await c.query(INDEX);
  await c.query('vacuum analyze spans');
  await c.query('checkpoint'); // everything flushed to the data files, not only to WAL
  const seconds = ms(t0) / 1000;
  if (n !== truth.spans) throw new Error(`loaded ${n} spans, truth says ${truth.spans}`);
  // The disk after the readiness barrier (COPY, indexes, VACUUM, CHECKPOINT), server still running, before any query.
  const snap = await snapshotAt('after-load');
  // disk = the old disk_bytes: pg_total_relation_size('spans') after the CHECKPOINT, the same call as L.
  fs.writeFileSync(stateFile, JSON.stringify({ seconds, disk: snap.published_file_bytes.bytes, snap }));
  console.log(JSON.stringify({ engine: 'paradedb', variant, profile, ingest_seconds: +seconds.toFixed(2), published_GB: +(snap.published_file_bytes.bytes / 1e9).toFixed(3), folder_GB: snap.folder_file_bytes.bytes == null ? null : +(snap.folder_file_bytes.bytes / 1e9).toFixed(3) }));
  await c.end();
  process.exit(0);
}

const same = (a, b) => JSON.stringify(a) === JSON.stringify(b);
// Word: term query on input OR output (indexed text is lowercased words; needles are lowercase). A term query does not tokenize its
// argument (https://www.paradedb.com/docs/reference/full-text/term).
// Phrase: pdb.phrase = the words adjacent and in order, inside input or inside output (https://www.paradedb.com/docs/reference/full-text/phrase).
const wordOf = w => `(input @@@ pdb.term('${w}') or output @@@ pdb.term('${w}'))`;
const phraseOf = p => { const a = `ARRAY[${p.split(' ').map(x => `'${x}'`)}]`; return `(input @@@ pdb.phrase(${a}) or output @@@ pdb.phrase(${a}))`; };
// Equality on a literal field is written with === (the term operator), so that every query has a ParadeDB operator: without one the
// index is not used for filters, Top K, sums or joins (https://www.paradedb.com/docs/reference/filtering/indexed,
// .../full-text/top-k, .../aggregates/limitations, .../joins/overview). On a literal field === is an exact string match, like =.
// Text ORDER BY keys get COLLATE "C" (byte order), which Top K needs (.../full-text/top-k#collation); for the hex ids it is the same order
// as the truth (JavaScript string compare).
const Q7_FROM = `from spans r where r.spanType === 'agent_run'
      and r.traceId in (select traceId from spans where spanType === 'tool_call' and error is not null)
      and r.traceId in (select traceId from spans where spanType === 'model_generation' and model === $1::text)`;
const SQL = {
  Q1: [`select count(*)::int n from spans where ${wordOf(RARE)}`, []],
  Q2: [`select spanId from spans where ${wordOf(COMMON)} order by startedAt desc, spanId collate "C" limit 50`, []],
  Q3: [`select count(*)::int n from spans where ${phraseOf(PHRASE)}`, []],
  Q4: ['select * from spans where traceId = $1', [truth.q4_traces[0]?.traceId]],
  Q5: [`select traceId from spans where spanType === 'agent_run' and userId === $1::text order by startedAt desc, traceId collate "C" limit 50`, [Q5_USER]],
  // sum(a) + sum(b) instead of sum(a + b): plain column sums can run in the index; the answer is the same (no nulls in model_generation tokens).
  Q6: [`select model, (sum(inputTokens) + sum(outputTokens))::bigint n from spans where spanType === 'model_generation' and startedAt >= $1 group by model`, [AGG_FROM]],
  Q7n: [`select count(*)::int n ${Q7_FROM}`, [Q7_MODEL]],
  Q7: [`select r.traceId ${Q7_FROM} order by r.startedAt desc, r.traceId collate "C" limit 50`, [Q7_MODEL]],
  Q8: [`select count(*)::int n from spans where ${wordOf(COMMON)} and spanType === 'tool_call' and startedAt >= $1`, [AGG_FROM]],
};
const run = id => rows(...SQL[id]);
// Each query builds its answer inside the timed part and returns its check (bench/fair.mjs runQueries).
const Q = {
  Q1: async () => {
    const [r] = await run('Q1');
    return () => [r.n === truth.q1_rare_spans, `count=${r.n}`];
  },
  Q2: async () => {
    const ids = (await run('Q2')).map(x => x.spanid);
    return () => [same(ids, truth.q2_newest50), `rows=${ids.length}`];
  },
  Q3: async () => {
    const [r] = await run('Q3');
    return () => [r.n === truth.q3_phrase_spans, `count=${r.n}`];
  },
  Q4: async () => {
    const times = [], got = [];
    let bytes = 0;
    for (const t of truth.q4_traces) {
      const t0 = process.hrtime.bigint();
      // The answer: the 14 fields under their contract names, inside the timer (Postgres folds the names to lowercase;
      // bigint stays the driver's text, which the check reads exactly).
      const spans = (await rows(SQL.Q4[0], [t.traceId])).map(x => Object.fromEntries(cols.map(k => [k, x[k.toLowerCase()]])));
      for (const x of spans) bytes += x.input.length + x.output.length;
      times.push(ms(t0));
      got.push([spans, t]);
    }
    times.sort((a, b) => a - b);
    return { ms: times[times.length >> 1], check: () => {
      let ok = true, why = '';
      for (const [spans, t] of got) { // outside the timed part: only the comparison with the data
        const [good, w] = checkQ4Trace(spans, t);
        if (!good && ok) why = w;
        ok &&= good;
      }
      return [ok, `payload_chars=${bytes}${why && ' ' + why}`];
    } };
  },
  Q5: async () => {
    const ids = (await run('Q5')).map(x => x.traceid);
    return () => [same(ids, truth.q5_newest50), `rows=${ids.length}`];
  },
  Q6: async () => {
    const r = await run('Q6');
    const got = Object.fromEntries(r.map(x => [x.model, Number(x.n)]));
    return () => [sameSums(got, r.length, truth.q6_tokens_by_model), `groups=${r.length}`];
  },
  Q7: async () => {
    const [n] = await run('Q7n');
    const ids = (await run('Q7')).map(x => x.traceid);
    return () => [n.n === truth.q7_traces && same(ids, truth.q7_newest50), `count=${n.n}`];
  },
  Q8: async () => {
    const [r] = await run('Q8');
    return () => [r.n === truth.q8_spans, `count=${r.n}`];
  },
};

// Before the first timed query, in the query connection: Postgres has no answer cache, and no query-result cache was found
// in the pg_search 0.27.1 settings; the pg_search settings of this session are recorded so a reader sees every switch.
const settingsOf = async where => Object.fromEntries((await rows(`select name, current_setting(name) v from pg_settings where ${where} order by name`)).map(x => [x.name, x.v]));
const caches_checked = {
  statement: 'No query-answer or intermediate-result cache to turn off: PostgreSQL core has none (https://www.postgresql.org/docs/18/runtime-config-resource.html), and none was found in the pg_search 0.27.1 settings (https://www.paradedb.com/docs/reference/configuration). Read from pg_settings in the query session before the first timed query:',
  pg_settings: await settingsOf(`name in ('shared_buffers', 'effective_cache_size', 'work_mem', 'maintenance_work_mem', 'max_wal_size')`),
  paradedb_settings: await settingsOf(`name like 'paradedb.%'`),
};
const queries = await runQueries(Q);
// After the timed runs: which plan each query got (ParadeDB scans and Top K show in EXPLAIN), so a reader can see what ran in the index.
const plans = {};
for (const id of Object.keys(SQL)) {
  try {
    const p = (await rows(`explain (costs off) ${SQL[id][0]}`, SQL[id][1])).map(x => x['QUERY PLAN']);
    plans[id] = p.filter(l => /Scan|TopK|Exec Method|Aggregate|Join|Sort|Limit/.test(l)).map(l => l.trim()).join(' | ').slice(0, 600);
  } catch (e) { plans[id] = `explain failed: ${errorNote(e, 'EXPLAIN_ERROR')}`; }
  console.log('plan', id, plans[id]);
}
const afterQueries = await snapshotAt('after-queries');
const ing = JSON.parse(fs.readFileSync(stateFile, 'utf8'));
const [{ version }] = await rows('select version()');
const [{ extversion: pgs }] = await rows(`select extversion from pg_extension where extname = 'pg_search'`);
const conf = await rows(`select name, current_setting(name) v from pg_settings where source not in ('default', 'override', 'client') order by name`);
const dur = Object.fromEntries((await rows(`select name, setting from pg_settings where name in ('fsync', 'synchronous_commit', 'wal_sync_method', 'full_page_writes', 'wal_level')`)).map(x => [x.name, x.setting]));
fs.writeFileSync(resultFile, JSON.stringify({
  engine: 'paradedb', variant, profile, version: `${version} + pg_search ${pgs}`,
  settings: `Docker ${process.env.IMAGE} image (pg_search ${pgs}), new container per run in the server lane of bench/lane.sh (SERVER_MEM=${process.env.SERVER_MEM}, SERVER_CPUS=${process.env.SERVER_CPUS}, swap off; ` +
    'the limits Docker applied and the image digest are in runtime.container), --shm-size 1g, data bind-mounted from bench/paradedb/.data/<profile>-<variant> (Docker Desktop virtiofs, emptied before each run). ' +
    `Non-default: ${conf.map(x => `${x.name}=${x.v}`).join(', ')} ` +
    '(same Postgres settings as bench/postgres: shared_buffers = 1/4 and effective_cache_size = 3/4 of the lane memory, maintenance_work_mem 1GB, work_mem 64MB, max_wal_size 8GB). ' +
    `pg_search settings (read in the query session): ${Object.entries(caches_checked.paradedb_settings).map(([k, v]) => `${k}=${v}`).join(', ')}. ` +
    `Load: COPY FROM STDIN via pg-copy-streams, then the same B-trees as bench/postgres, then ONE bm25 index: ${INDEX.replace(/\s+/g, ' ')}; then VACUUM ANALYZE, CHECKPOINT. ` +
    'Index columns: ids, spanType, model, userId and error as pdb.literal (exact, columnar by default: https://www.paradedb.com/docs/reference/tokenizers/available-tokenizers/literal); bigint columns columnar by default (https://www.paradedb.com/docs/reference/indexing/columnar); ' +
    'input/output as pdb.simple (split on non-alphanumeric, lowercase, no stemmer or stop words, positions kept; not columnar: https://www.paradedb.com/docs/reference/tokenizers/available-tokenizers/simple). ' +
    "Word = input @@@ pdb.term(w) OR output @@@ pdb.term(w); phrase = pdb.phrase(ARRAY[words]) on input OR output. Equality on literal fields uses === so every query has a ParadeDB operator (needed for filter, Top K, aggregate and join pushdown: https://www.paradedb.com/docs/reference/filtering/indexed); text ORDER BY keys COLLATE \"C\" (Top K needs byte order: https://www.paradedb.com/docs/reference/full-text/top-k). " +
    'Q6 = sum(inputTokens) + sum(outputTokens) per model (same answer as sum(a + b), plain column sums can be pushed down). Q7 = count and newest 50 roots with two IN subqueries (semi joins). The plan of each query is in `plans` (EXPLAIN after the timed runs). ' +
    'No query-result cache was found in the pg_search 0.27.1 settings (https://www.paradedb.com/docs/reference/configuration); Postgres has none. ' +
    'Queries run after a container restart (new server process); cold_ms: OS file cache may be warm.',
  ingest_seconds: ing.seconds, ingest_spans_per_sec: Math.round(truth.spans / ing.seconds), raw_bytes: truth.bytes,
  ...fairFields({
    durability: dur.fsync === 'on' && dur.synchronous_commit === 'on' ? 'disk-synced' : 'OS-buffered',
    durability_note: `fsync=${dur.fsync}, synchronous_commit=${dur.synchronous_commit}, wal_sync_method=${dur.wal_sync_method}, full_page_writes=${dur.full_page_writes} (read at run time): ` +
      'the COPY commit is acknowledged after its WAL is flushed (https://www.postgresql.org/docs/18/runtime-config-wal.html); the indexes are built after the COPY and the load ends with CHECKPOINT. ' +
      'The fsync runs in the Linux VM of Docker Desktop on a virtiofs bind mount of a macOS folder; whether the host then does a full flush (F_FULLFSYNC) was not checked.',
    caches_off: 'No answer or intermediate-result cache exists to turn off: Postgres has none, and no query-result cache was found in the pg_search 0.27.1 settings (https://www.paradedb.com/docs/reference/configuration). ' +
      'Kept on: shared_buffers (page cache) and the OS file cache; pg_search bitmap postings (an index structure, built at index time: https://www.paradedb.com/docs/reference/indexing/bitmap-postings).',
    caches_checked,
    disk: diskFields([ing.snap, afterQueries], { bytes: ing.disk,
      note: "pg_total_relation_size('spans') after VACUUM ANALYZE and CHECKPOINT: heap, TOAST, 3 B-trees and the bm25 index; the same number as published_file_bytes after the load, no WAL, catalog or other file of the cluster" }),
  }),
  ...runtimeFields({ laneFile: process.env.LANE_FILE || lane }),
  plans, queries,
}, null, 1));
await c.end();
exitOnWrong(queries);
