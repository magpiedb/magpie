// PostgreSQL + tsvector GIN. One spans table, COPY bulk load, one text vector per field (input, output), GIN per field.
// usage: node bench/postgres/run.mjs ingest|query <profile> [variant=gin|gin-stored]   (server started by run.sh)
//   gin:        GIN on the expressions to_tsvector('simple', input) and to_tsvector('simple', output); no stored vector.
//               A phrase check re-parses the text of each candidate row (GIN keeps no positions:
//               https://www.postgresql.org/docs/18/textsearch-indexes.html).
//   gin-stored: the same vectors as generated STORED columns (more disk, no re-parse on recheck), GIN on the columns
//               (https://www.postgresql.org/docs/18/textsearch-tables.html "a separate tsvector column", ddl-generated-columns.html).
// Both keep positions (no strip()), so the phrase operator <-> works (https://www.postgresql.org/docs/18/textsearch-controls.html).
import pg from 'pg';
import { from as copyFrom } from 'pg-copy-streams';
import fs from 'node:fs';
import path from 'node:path';
import readline from 'node:readline';
import { pipeline } from 'node:stream/promises';
import { resultFile, checkQ4Trace, useQ4Ref, fairFields, pathBytes, exitOnWrong } from '../fair.mjs';

const VARIANTS = ['gin', 'gin-stored'];
const [mode, profile = 'dev', variant = 'gin'] = process.argv.slice(2);
if (!VARIANTS.includes(variant)) throw new Error(`unknown variant ${variant}; one of ${VARIANTS}`);
const root = path.resolve(import.meta.dirname, '../..');
const dataDir = path.join(root, 'data', profile);
const pgDataDir = path.join(import.meta.dirname, '.data'); // bind mount of /var/lib/postgresql (run.sh)
const stateFile = path.join(pgDataDir, `${profile}-${variant}.ingest.json`); // .data root: not in .data/<major>, so not counted as store
const truth = JSON.parse(fs.readFileSync(path.join(dataDir, 'truth.json'), 'utf8'));
useQ4Ref(dataDir); // the reference of the Q4 value check (bench/q4-ref.mjs)
const { RARE, COMMON, PHRASE } = truth.needles;
const { AGG_FROM, Q5_USER, Q7_MODEL } = truth.params;
const ms = t0 => Number(process.hrtime.bigint() - t0) / 1e6;

const c = new pg.Client({ host: 'localhost', port: 15432, user: 'postgres', password: 'bench', database: 'postgres' });
await c.connect();
const rows = async (sql, params = []) => (await c.query(sql, params)).rows;
const stored = variant === 'gin-stored';
// The vector of one field. gin: the index expression (a query must use the same text to use the index). gin-stored: the column.
const V = { input: stored ? 'tsv_input' : `to_tsvector('simple', input)`, output: stored ? 'tsv_output' : `to_tsvector('simple', output)` };

if (mode === 'ingest') {
  await c.query('drop table if exists spans');
  const t0 = process.hrtime.bigint();
  const gen = stored
    ? `, tsv_input tsvector generated always as (to_tsvector('simple', input)) stored,
       tsv_output tsvector generated always as (to_tsvector('simple', output)) stored`
    : '';
  await c.query(`create table spans (traceId text not null, userId text, spanId text not null, parentSpanId text, name text,
    spanType text not null, model text, startedAt bigint not null, endedAt bigint, inputTokens bigint, outputTokens bigint,
    error text, input text not null, output text not null${gen})`);
  // true when to_tsvector cut a position list: positions are capped at 16383 and at most 256 are kept per lexeme
  // (https://www.postgresql.org/docs/18/textsearch-limitations.html). Then <-> can miss (or, at the cap, falsely find) a
  // phrase, so Q3 rechecks such a row on its raw text. >= is conservative: a row exactly at a limit is rechecked too.
  await c.query(`create or replace function tsv_capped(v tsvector) returns boolean language sql immutable parallel safe as
    $$ select exists (select 1 from unnest(v) u where cardinality(u.positions) >= 256 or u.positions[cardinality(u.positions)] >= 16383) $$`);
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
  await c.query(`create index spans_tsv_input on spans using gin (${V.input})`);
  await c.query(`create index spans_tsv_output on spans using gin (${V.output})`);
  await c.query('vacuum analyze spans'); // also empties the GIN pending lists (https://www.postgresql.org/docs/18/gin.html#GIN-FAST-UPDATE)
  await c.query('checkpoint'); // everything flushed to the data files, not only to WAL
  const seconds = ms(t0) / 1000;
  const [{ disk }] = await rows(`select pg_total_relation_size('spans')::bigint disk`);
  const [{ wal }] = await rows(`select coalesce(sum(size), 0)::bigint wal from pg_ls_waldir()`);
  const [{ major }] = await rows(`select current_setting('server_version_num')::int / 10000 major`);
  // PGDATA of the postgres:18 image is /var/lib/postgresql/18/docker = .data/18/docker on this side of the bind mount.
  const store = pathBytes(path.join(pgDataDir, String(major)));
  if (n !== truth.spans) throw new Error(`loaded ${n} spans, truth says ${truth.spans}`);
  const [{ m }] = await rows('select count(*)::int m from spans');
  if (m !== truth.spans) throw new Error(`table has ${m} spans, truth says ${truth.spans}`);
  fs.mkdirSync(pgDataDir, { recursive: true });
  fs.writeFileSync(stateFile, JSON.stringify({ seconds, disk: Number(disk), wal: Number(wal), store: store || null }));
  console.log(JSON.stringify({ engine: 'postgres', variant, profile, ingest_seconds: +seconds.toFixed(2), disk_GB: +(disk / 1e9).toFixed(3), store_GB: +(store / 1e9).toFixed(3) }));
  await c.end();
  process.exit(0);
}

const same = (a, b) => JSON.stringify(a) === JSON.stringify(b);
// Whole word: the one lexeme in input OR in output (two GIN indexes; the planner ORs two bitmaps).
const word = p => `(${V.input} @@ to_tsquery('simple', ${p}) or ${V.output} @@ to_tsquery('simple', ${p}))`;
// Phrase in ONE field (no phrase across the field boundary): every word present (GIN), then <-> on the positions;
// a row whose vector was capped (tsv_capped) is checked on its raw text with a word-bounded regex instead.
const phraseRe = '\\m' + PHRASE.split(/\s+/).map(w => w.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')).join('\\W+') + '\\M';
const phraseIn = col => `(${V[col]} @@ plainto_tsquery('simple', $1) and case when tsv_capped(${V[col]}) then ${col} ~* $2 else ${V[col]} @@ phraseto_tsquery('simple', $1) end)`;
// pg returns lowercased names and bigint as text: map to the 14 fields of the contract, numbers as numbers (outside the timer).
const FIELDS = ['traceId', 'userId', 'spanId', 'parentSpanId', 'name', 'spanType', 'model', 'startedAt', 'endedAt', 'inputTokens', 'outputTokens', 'error', 'input', 'output'];
const toSpan = r => Object.fromEntries(FIELDS.map(f => [f, r[f.toLowerCase()] ?? null]));
const Q = {
  Q1: async () => {
    const [r] = await rows(`select count(*)::int n from spans where ${word('$1')}`, [RARE]);
    return [r.n === truth.q1_rare_spans, `count=${r.n}`];
  },
  Q2: async () => {
    const r = await rows(`select spanId from spans where ${word('$1')} order by startedAt desc, spanId limit 50`, [COMMON]);
    return [same(r.map(x => x.spanid), truth.q2_newest50), `rows=${r.length}`];
  },
  Q3: async () => {
    const [r] = await rows(`select count(*)::int n from spans where ${phraseIn('input')} or ${phraseIn('output')}`, [PHRASE, phraseRe]);
    return [r.n === truth.q3_phrase_spans, `count=${r.n}`];
  },
  Q4: async () => {
    const times = [], got = [];
    for (const t of truth.q4_traces) {
      const t0 = process.hrtime.bigint();
      const r = await rows(`select ${FIELDS.join(', ')} from spans where traceId = $1`, [t.traceId]);
      let chars = 0; // the text is read in the client
      for (const x of r) chars += x.input.length + x.output.length;
      times.push(ms(t0));
      got.push([r, t, chars]);
    }
    const bad = got.map(([r, t]) => checkQ4Trace(r.map(toSpan), t)).find(([ok]) => !ok); // outside the timed part
    times.sort((a, b) => a - b);
    return [!bad, bad ? bad[1] : `payload_chars=${got.reduce((n, g) => n + g[2], 0)}`, times[times.length >> 1]];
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
    const [r] = await rows(`select count(*)::int n from spans where ${word('$1')} and spanType = 'tool_call' and startedAt >= $2`, [COMMON, AGG_FROM]);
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
    if (!res[0] && ok) note = res[1]; // keep the first failure
    ok &&= res[0];
    if (ok) note = res[1];
  }
  queries[id] = { ok, cold_ms: +runs[0].toFixed(3), warm_ms: runs.slice(1).map(x => +x.toFixed(3)), note };
  const warm = [...queries[id].warm_ms].sort((a, b) => a - b)[3];
  console.log(id, ok ? 'ok ' : 'FAIL', `cold=${queries[id].cold_ms}ms warm_p50=${warm}ms`, note);
}
// How many rows had a cut position list (Q3 checks them on the raw text): a fact of the data, not timed.
const [capped] = await rows(`select count(*) filter (where tsv_capped(${V.input}))::int input, count(*) filter (where tsv_capped(${V.output}))::int output from spans`);
const ing = JSON.parse(fs.readFileSync(stateFile, 'utf8'));
const [{ version }] = await rows('select version()');
const conf = await rows(`select name, current_setting(name) v from pg_settings where source not in ('default', 'override', 'client') order by name`);
const [dur] = await rows(`select current_setting('fsync') fsync, current_setting('synchronous_commit') sc, current_setting('full_page_writes') fpw, current_setting('wal_sync_method') wsm`);
const file = resultFile(`postgres-${variant}-${profile}.json`);
fs.writeFileSync(file, JSON.stringify({
  engine: 'postgres', variant, profile, version,
  settings: `Docker postgres:18.7 image, fresh container per run, --memory 4g, --shm-size 1g, data bind-mounted from bench/postgres/.data (Docker Desktop virtiofs), emptied before each run. ` +
    `Non-default: ${conf.map(x => `${x.name}=${x.v}`).join(', ')} ` +
    '(shared_buffers 1GB: ~1/4 of the container; maintenance_work_mem 1GB: faster GIN/B-tree builds; work_mem 64MB: sorts in RAM; max_wal_size 8GB: no forced checkpoints during COPY). ' +
    `Load: COPY FROM STDIN (text format) via pg-copy-streams, then B-tree spans(traceId), spans(userId, startedAt), spans(spanType, startedAt), ` +
    (stored
      ? "generated STORED columns tsv_input = to_tsvector('simple', input), tsv_output = to_tsvector('simple', output) (computed during COPY), GIN on each column, "
      : "GIN on the expression to_tsvector('simple', input) and on to_tsvector('simple', output) (no stored vector; a phrase recheck re-parses the text), ") +
    'VACUUM ANALYZE (empties the GIN pending lists), CHECKPOINT. One vector per field, positions kept (no strip()): a phrase cannot cross from input to output (https://www.postgresql.org/docs/18/textsearch-controls.html). ' +
    "Word = vector(input) @@ to_tsquery('simple', w) OR vector(output) @@ ...; phrase = per field: plainto_tsquery (every word, GIN) AND (phraseto_tsquery a <-> b <-> c on the positions, or a word-bounded regex on the raw text when tsv_capped(vector): " +
    'a lexeme with 256 positions or a position at 16383, the limits of https://www.postgresql.org/docs/18/textsearch-limitations.html; the regex is the exact fallback the limits need). ' +
    `Rows with a capped vector in this data: input ${capped.input}, output ${capped.output}. Other limits: a tsvector is at most 1 MB per field (a longer text fails the load), a lexeme below 2 KB. ` +
    "The 'simple' config lowercases with the default parser: it keeps URLs, emails and hyphenated words as tokens too (https://www.postgresql.org/docs/18/textsearch-parsers.html); the generated data has plain words. " +
    'Queries run after a container restart (new server process); cold_ms: OS file cache may be warm.',
  ...fairFields({
    durability: 'disk-synced',
    durability_note: `fsync=${dur.fsync}, synchronous_commit=${dur.sc}, full_page_writes=${dur.fpw}, wal_sync_method=${dur.wsm} (defaults): a commit returns after its WAL is flushed with ${dur.wsm} ` +
      '(https://www.postgresql.org/docs/18/runtime-config-wal.html, https://www.postgresql.org/docs/18/wal-reliability.html). The load is one COPY = one commit. ' +
      'In Docker the fsync is the one of the Linux VM of Docker Desktop on a virtiofs bind mount: whether it reaches the Mac disk as F_FULLFSYNC was not checked.',
    caches_off: 'PostgreSQL core has no answer or intermediate-result cache (https://www.postgresql.org/docs/18/runtime-config-resource.html: shared_buffers is a page cache). Nothing to turn off; shared_buffers and the OS page cache stay warm.',
    disk_live_bytes: ing.disk,
    disk_store_bytes: ing.store,
    disk_note: "live = pg_total_relation_size('spans'): heap, TOAST, every index (and in gin-stored the stored vectors), after VACUUM + CHECKPOINT (https://www.postgresql.org/docs/18/functions-admin.html). " +
      `store = file lengths of the whole data directory (PGDATA: every database, catalog, WAL ${ing.wal} bytes by pg_ls_waldir(), config), measured from the host side of the bind mount after the CHECKPOINT. disk_bytes = live (as before).`,
  }),
  ingest_seconds: ing.seconds, ingest_spans_per_sec: Math.round(truth.spans / ing.seconds), disk_bytes: ing.disk, raw_bytes: truth.bytes, queries,
}, null, 1));
console.log('wrote', file);
await c.end();
exitOnWrong(queries);
