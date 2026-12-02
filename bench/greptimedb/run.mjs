// GreptimeDB standalone: append-only table, tantivy fulltext index on input/output, COPY FROM json (server side).
// usage: node bench/greptimedb/run.mjs ingest|query <profile> [variant=fulltext|fulltext-sync]   (server started by run.sh;
// the two variants differ only in [wal] sync_write, set by run.sh)
import pg from 'pg';
import fs from 'node:fs';
import path from 'node:path';
import { resultFile, checkQ4Trace, useQ4Ref, fairFields, pathBytes, exitOnWrong } from '../fair.mjs';

const [mode, profile = 'dev', variant = 'fulltext'] = process.argv.slice(2);
if (!['fulltext', 'fulltext-sync'].includes(variant)) throw new Error(`unknown variant ${variant}`);
const MEM = process.env.MEM || '4g';
const root = path.resolve(import.meta.dirname, '../..');
const dataDir = path.join(root, 'data', profile);
const dataRoot = path.join(import.meta.dirname, '.data'); // bind mount of /greptimedb_data (run.sh)
const stateFile = path.join(dataRoot, `${profile}-${variant}.ingest.json`); // written after the disk size is taken
const truth = JSON.parse(fs.readFileSync(path.join(dataDir, 'truth.json'), 'utf8'));
useQ4Ref(dataDir); // the reference of the Q4 value check (bench/q4-ref.mjs)
const { RARE, COMMON, PHRASE } = truth.needles;
const { AGG_FROM, Q5_USER, Q7_MODEL } = truth.params;
const ms = t0 => Number(process.hrtime.bigint() - t0) / 1e6;

// timestamp(3) comes as a pg timestamp without time zone: read it as UTC ms (the default parser uses the local zone).
pg.types.setTypeParser(1114, s => Date.parse(s.replace(' ', 'T') + 'Z'));
pg.types.setTypeParser(1184, s => Date.parse(s));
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
  const disk = diskBytes(dataRoot); // as before: every file under .data, logs included
  const store = pathBytes(dataRoot) - pathBytes(path.join(dataRoot, 'logs')); // the state file is written below, after this
  // live: the SST files + index files of the table's regions (information_schema.region_statistics, sst_size and index_size;
  // src/catalog/src/system_schema/information_schema/region_statistics.rs at v1.3.1).
  let st = null, live = null; // not measured (null) when the statistics table cannot be read: the load itself is fine
  try {
    [st] = await rows(`select sum(sst_size) sst, sum(index_size) idx, sum(manifest_size) man, sum(disk_size) dsk
      from information_schema.region_statistics
      where table_id = (select table_id from information_schema.tables where table_name = 'spans' and table_schema = 'public')`);
    live = st && st.sst != null ? Number(st.sst) + Number(st.idx) : null;
  } catch (e) { st = { error: String(e.message).slice(0, 200) }; }
  fs.mkdirSync(dataRoot, { recursive: true });
  fs.writeFileSync(stateFile, JSON.stringify({ seconds, disk, store, live, region: st ?? null }));
  console.log(JSON.stringify({ engine: 'greptimedb', variant, profile, ingest_seconds: +seconds.toFixed(2), disk_GB: +(disk / 1e9).toFixed(3), live, region: st }));
  await c.end();
  process.exit(0);
}

const same = (a, b) => JSON.stringify(a) === JSON.stringify(b);
// Text search through the Tantivy full-text index. In v1.3.1 only matches() uses it; matches_term scans
// ("tantivy: matches() queries. matches_term does not use the Tantivy index", https://docs.greptime.com/user-guide/manage-data/data-index/;
// 1.3.0-beta.2: "Tantivy-backed indexes no longer serve matches_term", https://docs.greptime.com/release-notes/release-1-3-0-beta-2/).
// matches(col, 'w') = a Tantivy term query on the index, then the row filter col LIKE '%w%' (src/common/function/src/scalars/matches.rs
// at v1.3.1): a substring, not a whole word. AND matches_term(col, 'w') makes it the exact whole word of the SPEC on the rows the index
// kept (for a Tantivy index the applier skips terms: src/mito2/src/sst/index/fulltext_index/applier.rs apply_fine).
// The index applier takes only AND-ed predicates (applier/builder.rs extract_requests: an OR is skipped, so
// `matches(input) OR matches(output)` scans every row). So "in input OR in output" is a UNION of two indexed selects in ONE SQL
// statement; UNION (distinct) on (traceId, spanId) counts a span with the word in both fields once.
const wordIn = w => col => `(matches("${col}", ${q(w)}) and matches_term("${col}", ${q(w)}))`;
// A quoted phrase: a Tantivy phrase query on positions (the index field is TEXT, with positions: src/index/src/fulltext_index/create/tantivy.rs),
// then the row filter col LIKE '%a b c%' on the raw text of that one field (no phrase across fields).
const phraseIn = p => col => `matches("${col}", ${q(`"${p}"`)})`;
const either = (pred, extra = '') => `(select "traceId", "spanId", "startedAt" from spans where ${pred('input')}${extra}
  union select "traceId", "spanId", "startedAt" from spans where ${pred('output')}${extra}) u`;
const FIELDS = ['traceId', 'userId', 'spanId', 'parentSpanId', 'name', 'spanType', 'model', 'startedAt', 'endedAt', 'inputTokens', 'outputTokens', 'error', 'input', 'output'];
const Q = {
  Q1: async () => {
    const [r] = await rows(`select count(*) n from ${either(wordIn(RARE))}`);
    return [Number(r.n) === truth.q1_rare_spans, `count=${r.n}`];
  },
  Q2: async () => {
    const r = await rows(`select "spanId" from ${either(wordIn(COMMON))} order by "startedAt" desc, "spanId" limit 50`);
    return [same(r.map(x => x.spanId), truth.q2_newest50), `rows=${r.length}`];
  },
  Q3: async () => {
    const [r] = await rows(`select count(*) n from ${either(phraseIn(PHRASE))}`);
    return [Number(r.n) === truth.q3_phrase_spans, `count=${r.n}`];
  },
  Q4: async () => {
    const times = [], got = [];
    let bytes = 0;
    for (const t of truth.q4_traces) {
      const t0 = process.hrtime.bigint();
      const r = await rows(`select * from spans where "traceId" = ${q(t.traceId)}`);
      for (const x of r) bytes += x.input.length + x.output.length;
      times.push(ms(t0));
      got.push([r, t]);
    }
    // outside the timed part: all 14 fields back, equal to the source (bench/fair.mjs)
    const bad = got.map(([r, t]) => checkQ4Trace(r.map(x => Object.fromEntries(FIELDS.map(f => [f, x[f] ?? null]))), t)).find(([ok]) => !ok);
    times.sort((a, b) => a - b);
    return [!bad, bad ? bad[1] : `payload_chars=${bytes}`, times[times.length >> 1]];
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
    const [r] = await rows(`select count(*) n from ${either(wordIn(COMMON), ` and "spanType" = 'tool_call' and "startedAt" >= ${AGG_FROM}`)}`);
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
    if (!res[0] && ok) note = res[1]; // keep the first failure
    ok &&= res[0];
    if (ok) note = res[1];
  }
  queries[id] = { ok, cold_ms: +runs[0].toFixed(3), warm_ms: runs.slice(1).map(x => +x.toFixed(3)), note };
  const warm = [...queries[id].warm_ms].sort((a, b) => a - b)[3];
  console.log(id, ok ? 'ok ' : 'FAIL', `cold=${queries[id].cold_ms}ms warm_p50=${warm}ms`, note);
}
const ing = JSON.parse(fs.readFileSync(stateFile, 'utf8'));
const [{ version }] = await rows('select version()');
// The effective config of the running server (GET /config, src/servers/src/http.rs): proof that the caches are 0 and of sync_write.
let effective = 'GET /config failed';
try {
  const cfg = await (await fetch('http://localhost:14000/config')).text();
  effective = cfg.split('\n').filter(l => /^\s*(sync_write|sync_period|selector_result_cache_size|range_result_cache_size|prefilter_result_cache_size|result_cache_size|scan_memory_limit)\s*=/.test(l)).map(l => l.trim()).join('; ');
} catch (e) { effective += `: ${e.message}`; }
const syncWrite = variant === 'fulltext-sync';
const file = resultFile(`greptimedb-${variant}-${profile}.json`);
fs.writeFileSync(file, JSON.stringify({
  engine: 'greptimedb', variant, profile, version,
  settings: `Docker greptime/greptimedb:v1.3.1, standalone, fresh container per run, --memory ${MEM}, data bind-mounted from bench/greptimedb/.data (Docker Desktop virtiofs), emptied before each run, local fs storage (no object store). ` +
    "storage.copy_root=/data (env GREPTIMEDB_STANDALONE__STORAGE__COPY_ROOT): v1.2+ only allows server-side COPY from local paths below this root, so the read-only dataset mount is the root. region_engine.mito.scan_memory_limit=75% (bench/greptimedb/standalone.toml): the default 25% (1 GiB in a 4 GB container) made every query on heavy data fail with \"Exceeded memory limit\". " +
    `[wal] sync_write=${syncWrite} (env GREPTIMEDB_STANDALONE__WAL__SYNC_WRITE; ${syncWrite ? 'non-default: the disk-synced variant' : 'the default'}). ` +
    'Result caches 0 (standalone.toml): selector_result_cache_size, range_result_cache_size, prefilter_result_cache_size, [region_engine.mito.index] result_cache_size. ' +
    `Effective config read from GET /config after the queries: ${effective}. ` +
    "Table: append_mode='true' (no de-dup; a time index + primary key would otherwise merge rows with equal key); startedAt is the TIME INDEX timestamp(3); PRIMARY KEY (traceId) sorts rows by trace for Q4/Q7 " +
    "(not spanId: every row is unique so it would only add index size); inverted index on userId, spanType, model; FULLTEXT INDEX (analyzer English, case_sensitive false, backend tantivy) on input and output. " +
    "Word = matches(col, w) AND matches_term(col, w) per field: matches() is the function the Tantivy index serves in 1.3 (https://docs.greptime.com/user-guide/manage-data/data-index/), its row filter is a substring LIKE, so matches_term is the exact whole-word recheck. " +
    "Phrase = matches(col, '\"a b c\"') per field (Tantivy phrase on positions, then LIKE '%a b c%' on the raw text). " +
    'The full-text index applier takes only AND-ed predicates (an OR of two columns scans), so input OR output = UNION (distinct on traceId, spanId) of two indexed selects in one SQL statement. ' +
    'Before ANU-70 the harness used matches_term alone and OR: both scanned. Load: server-side COPY FROM json, then ADMIN flush_table + ADMIN compact_table (inside the timer). ' +
    'Queries run after a container restart; cold_ms: OS file cache may be warm.',
  ...fairFields({
    durability: syncWrite ? 'disk-synced' : 'OS-buffered',
    durability_note: (syncWrite
      ? '[wal] provider raft_engine, sync_write=true: "Whether to sync log file after every write" (src/common/wal/src/config/raft_engine.rs at v1.3.1), so a write is acknowledged after the WAL file is synced. '
      : '[wal] provider raft_engine, sync_write=false (default): the WAL is written to the OS at acknowledgment and fsynced only by the periodic sync_period ("restores periodic local WAL sync with the default sync_write = false", https://docs.greptime.com/release-notes/release-1-3-1/; the example file sets 5s, the struct default in src/common/wal/src/config/raft_engine.rs is None: the effective value is in settings). A machine crash can lose the acknowledged writes since the last sync. ') +
      'Keys and defaults: https://raw.githubusercontent.com/GreptimeTeam/greptimedb/v1.3.1/config/standalone.example.toml. The load ends with ADMIN flush_table (SST files written; whether the SST writer fsyncs was not checked). ' +
      'In Docker the sync is the one of the Linux VM of Docker Desktop on a virtiofs bind mount: whether it reaches the Mac disk as F_FULLFSYNC was not checked.',
    caches_off: 'region_engine.mito selector_result_cache_size=0, range_result_cache_size=0, prefilter_result_cache_size=0 ("Setting it to 0 to disable the cache", standalone.example.toml v1.3.1); ' +
      '[region_engine.mito.index] result_cache_size=0 (0 disables it: src/mito2/src/cache.rs v1.3.1, `(index_result_cache_size != 0).then(..)`). No SQL-level answer cache found in [query]. ' +
      `Page, SST-meta, vector and index content/metadata caches stay on (data caches). Effective values: ${effective}.`,
    disk_live_bytes: ing.live ?? null,
    disk_store_bytes: ing.store ?? null,
    disk_note: `live = sst_size + index_size of the table's regions in information_schema.region_statistics after flush + compact (${JSON.stringify(ing.region)}). ` +
      'store = file lengths of everything under the data home (.data = /greptimedb_data: SSTs, index files, manifests, WAL, metadata kv) minus the logs directory, measured on the host side of the bind mount. ' +
      'disk_bytes = as before: every file under .data, logs included.',
  }),
  ingest_seconds: ing.seconds, ingest_spans_per_sec: Math.round(truth.spans / ing.seconds), disk_bytes: ing.disk, raw_bytes: truth.bytes, queries,
}, null, 1));
console.log('wrote', file);
await c.end();
exitOnWrong(queries);
