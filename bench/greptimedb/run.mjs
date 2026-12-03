// GreptimeDB standalone: append-only table, tantivy fulltext index on input/output, COPY FROM json (server side).
// usage: node bench/greptimedb/run.mjs ingest|query <profile> [variant=fulltext|fulltext-sync]   (server started by run.sh;
// the two variants differ only in [wal] sync_write, set by run.sh)
import pg from 'pg';
import fs from 'node:fs';
import path from 'node:path';
import { resultFile, errorNote, runQueries, sameSums, checkQ4Trace, useQ4Ref, fairFields, runtimeFields, checkSettings, exitOnWrong } from '../fair.mjs';
import { snapshot, diskFields, namedFiles, variantPaths } from '../fair-disk.mjs';

const [mode, profile = 'dev', variant = 'fulltext'] = process.argv.slice(2);
if (!['fulltext', 'fulltext-sync'].includes(variant)) throw new Error(`unknown variant ${variant}`);
const root = path.resolve(import.meta.dirname, '../..');
const dataDir = path.join(root, 'data', profile);
// The store of this variant = the bind mount of /greptimedb_data, storage.data_home (run.sh). The state file is outside it.
const { store: dataRoot, state: stateFile } = variantPaths(import.meta.dirname, profile, variant);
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

// ---- Disk (bench/fair-disk.mjs) ----
// W by kind, paths relative to data_home (standalone.example.toml at v1.3.1: [wal] dir, [logging] dir, aux_path
// index_intermediate, region data and manifests under data/).
const RULES = [[/^logs\//, 'logs'], [/^wal\//, 'wal'], [/^metadata\//, 'metadata'], [/^data\/.*\/manifest\//, 'metadata'],
  [/^index_intermediate\//, 'temp'], [/cache/, 'cache'], [/^data\//, 'data']];
const BOUNDARY = 'one root: the store of this variant = storage.data_home /greptimedb_data (region data and manifests, WAL, metadata store, the log files in logs/). ' +
  'Outside on purpose: the read-only data set mount /data (copy_root, the input), standalone.toml, the image.';
// L: the SST and index (.puffin) files of the table's current version, named by information_schema.ssts_manifest (file_path and
// index_file_path relative to the File storage root = data_home; store-api/src/sst_entry.rs ManifestSstEntry and
// catalog/src/system_schema/information_schema/ssts.rs and tests/cases/standalone/common/information_schema/ssts.result at v1.3.1),
// visible files only, stat'ed on the host side of the bind mount. The manifest's own sizes and region_statistics
// (sst_size + index_size, the number before ANU-70) are the cross-checks. Only when the ssts_manifest query itself fails (an
// image without the table) is L the region_statistics figure, marked a proxy with the reason; when both fail, this throws.
// The file list is read before and after the walk.
const readPublished = async () => {
  const [t] = await rows(`select table_id from information_schema.tables where table_name = 'spans' and table_schema = 'public'`);
  if (!t) throw new Error('table spans not found in information_schema.tables');
  const id = Number(t.table_id);
  let region, manifest;
  try {
    [region] = await rows(`select sum(sst_size) sst, sum(index_size) idx, sum(manifest_size) man, sum(disk_size) dsk from information_schema.region_statistics where table_id = ${id}`);
  } catch (e) { region = { error: errorNote(e, 'STATS_ERROR') }; }
  try {
    manifest = await rows(`select file_path, file_size, index_file_path, index_file_size, visible from information_schema.ssts_manifest where table_id = ${id}`);
  } catch (e) {
    if (region?.sst == null) throw new Error('neither information_schema.ssts_manifest nor region_statistics could be read');
    return { key: JSON.stringify(region), published: { bytes: Number(region.sst) + Number(region.idx), exact: false,
      method: 'PROXY, the fallback: information_schema.ssts_manifest failed, so sst_size + index_size of information_schema.region_statistics',
      cross_check: { ssts_manifest: errorNote(e, 'SSTS_MANIFEST_ERROR'), region_statistics: region } } };
  }
  const ssts = manifest.filter(f => f.visible === true || f.visible === 't' || f.visible === 'true');
  if (!ssts.length) throw new Error('information_schema.ssts_manifest has no visible file of the table');
  const names = ssts.flatMap(f => [f.file_path, Number(f.index_file_size) > 0 ? f.index_file_path : null]).filter(Boolean).sort();
  const { bytes, files } = namedFiles(names.map(n => path.join(dataRoot, n)));
  return { key: names.join(), published: { bytes, files, exact: true,
    method: `st_size of the ${ssts.length} visible SST files and their index files named by information_schema.ssts_manifest (file_path, index_file_path under data_home), mapped to the host`,
    cross_check: { manifest_file_plus_index_size: ssts.reduce((n, f) => n + Number(f.file_size) + Number(f.index_file_size ?? 0), 0), region_statistics: region } } };
};
const settledSnapshot = async phase => {
  for (let i = 0; i < 3; i++) {
    const a = await readPublished();
    const snap = snapshot({ phase, roots: [dataRoot], rules: RULES, published: a.published, boundary: BOUNDARY });
    if ((await readPublished()).key === a.key) return snap;
  }
  throw new Error('the SST files changed during each of 3 disk inventories');
};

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
  const disk = diskBytes(dataRoot); // the legacy disk_bytes, as before: every file under the data home, logs included
  // The disk inventory after flush + compact, before any query.
  const after_load = await settledSnapshot('after-load');
  fs.writeFileSync(stateFile, JSON.stringify({ seconds, disk, after_load }, null, 1));
  const { folder_file_bytes: W, folder_allocated_bytes: A, published_file_bytes: L } = after_load;
  console.log(JSON.stringify({ engine: 'greptimedb', variant, profile, ingest_seconds: +seconds.toFixed(2), disk_GB: +(disk / 1e9).toFixed(3),
    W: W.bytes, A: A.bytes, L: L.bytes, problems: after_load.problems }));
  await c.end();
  process.exit(0);
}

if (!process.env.LANE_FILE) throw new Error('LANE_FILE is not set: run bench/greptimedb/run.sh (bench/lane.sh)');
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
// Each query builds its answer inside the timed part and returns its check (bench/fair.mjs runQueries).
const Q = {
  Q1: async () => {
    const [r] = await rows(`select count(*) n from ${either(wordIn(RARE))}`);
    const n = Number(r.n);
    return () => [n === truth.q1_rare_spans, `count=${n}`];
  },
  Q2: async () => {
    const ids = (await rows(`select "spanId" from ${either(wordIn(COMMON))} order by "startedAt" desc, "spanId" limit 50`)).map(x => x.spanId);
    return () => [same(ids, truth.q2_newest50), `rows=${ids.length}`];
  },
  Q3: async () => {
    const [r] = await rows(`select count(*) n from ${either(phraseIn(PHRASE))}`);
    const n = Number(r.n);
    return () => [n === truth.q3_phrase_spans, `count=${n}`];
  },
  Q4: async () => {
    const times = [], got = [];
    let bytes = 0;
    for (const t of truth.q4_traces) {
      const t0 = process.hrtime.bigint();
      // The answer is built inside the timer: each row as the 14 fields (a missing value as null).
      const spans = (await rows(`select * from spans where "traceId" = ${q(t.traceId)}`)).map(x => Object.fromEntries(FIELDS.map(f => [f, x[f] ?? null])));
      for (const x of spans) bytes += x.input.length + x.output.length;
      times.push(ms(t0));
      got.push([spans, t]);
    }
    times.sort((a, b) => a - b);
    return { ms: times[times.length >> 1], check: () => {
      // outside the timed part: only the compare of all 14 fields with the source (bench/fair.mjs)
      const bad = got.map(([spans, t]) => checkQ4Trace(spans, t)).find(([ok]) => !ok);
      return [!bad, bad ? bad[1] : `payload_chars=${bytes}`];
    } };
  },
  Q5: async () => {
    const ids = (await rows(`select "traceId" from spans where "spanType" = 'agent_run' and "userId" = ${q(Q5_USER)} order by "startedAt" desc, "traceId" limit 50`)).map(x => x.traceId);
    return () => [same(ids, truth.q5_newest50), `rows=${ids.length}`];
  },
  Q6: async () => {
    const r = await rows(`select model, sum("inputTokens" + "outputTokens") n from spans where "spanType" = 'model_generation' and "startedAt" >= ${AGG_FROM} group by model`);
    const got = Object.fromEntries(r.map(x => [x.model, Number(x.n)]));
    return () => [sameSums(got, r.length, truth.q6_tokens_by_model), `groups=${r.length}`];
  },
  Q7: async () => {
    const m = `from spans r where r."spanType" = 'agent_run'
      and r."traceId" in (select "traceId" from spans where "spanType" = 'tool_call' and "error" is not null)
      and r."traceId" in (select "traceId" from spans where "spanType" = 'model_generation' and model = ${q(Q7_MODEL)})`;
    const [n] = await rows(`select count(*) n ${m}`);
    const count = Number(n.n);
    const ids = (await rows(`select r."traceId" ${m} order by r."startedAt" desc, r."traceId" limit 50`)).map(x => x.traceId);
    return () => [count === truth.q7_traces && same(ids, truth.q7_newest50), `count=${count}`];
  },
  Q8: async () => {
    const [r] = await rows(`select count(*) n from ${either(wordIn(COMMON), ` and "spanType" = 'tool_call' and "startedAt" >= ${AGG_FROM}`)}`);
    const n = Number(r.n);
    return () => [n === truth.q8_spans, `count=${n}`];
  },
};

// The effective config of the running server, read BEFORE the first timed query (a mismatch throws: no time is taken). GET /config
// is the TOML of the merged options (toml::to_string of the StandaloneOptions: src/frontend/src/server.rs,
// src/servers/src/http/handler.rs at v1.3.1). Read as flat 'section.key' = value. A ReadableSize of 0 is written "0KiB"
// (src/common/base/src/readable_size.rs at v1.3.1); any written form of zero reads as 0, anything else stays as it is.
const tomlFlat = text => {
  const out = {};
  let sec = '';
  for (const line of text.split('\n')) {
    const h = /^\s*\[\[?\s*([^\]]+?)\s*\]\]?\s*$/.exec(line);
    if (h) { sec = `${h[1]}.`; continue; }
    const kv = /^\s*([A-Za-z0-9_]+)\s*=\s*(.*?)\s*$/.exec(line);
    if (kv) out[sec + kv[1]] = kv[2].replace(/^"(.*)"$/, '$1');
  }
  return out;
};
const zero = v => (/^\s*0+(\.0+)?\s*([KMGTP]i?)?B?\s*$/i.test(String(v)) ? 0 : v);
const cfgRes = await fetch('http://localhost:14000/config');
if (!cfgRes.ok) throw new Error(`GET /config: ${cfgRes.status}`);
const cfg = tomlFlat(await cfgRes.text());
const CACHE_KEYS = ['region_engine.mito.selector_result_cache_size', 'region_engine.mito.range_result_cache_size',
  'region_engine.mito.prefilter_result_cache_size', 'region_engine.mito.index.result_cache_size'];
const caches_checked = checkSettings(Object.fromEntries(CACHE_KEYS.map(k => [k, 0])), Object.fromEntries(CACHE_KEYS.map(k => [k, zero(cfg[k])])), 'greptimedb GET /config');
// The variant's durability is a setting too: the server must run with the sync_write of the variant.
const syncWrite = variant === 'fulltext-sync';
checkSettings({ 'wal.sync_write': syncWrite }, cfg, 'greptimedb GET /config [wal]');
const effective = ['wal.sync_write', 'wal.sync_period', 'region_engine.mito.scan_memory_limit', ...CACHE_KEYS].map(k => `${k}=${cfg[k]}`).join('; ');

const queries = await runQueries(Q);
const ing = JSON.parse(fs.readFileSync(stateFile, 'utf8'));
const after_queries = snapshot({ phase: 'after-queries', roots: [dataRoot], rules: RULES,
  published: { bytes: null, reason: 'not measured after the queries' }, boundary: BOUNDARY });
const [{ version }] = await rows('select version()');
const file = resultFile(`greptimedb-${variant}-${profile}.json`);
fs.writeFileSync(file, JSON.stringify({
  engine: 'greptimedb', variant, profile, version,
  settings: `Docker ${process.env.IMAGE} (GREPTIMEDB_IMAGE overrides; the doc and source links are for the pin v1.3.1), standalone, fresh container per run, server lane SERVER_MEM=${process.env.SERVER_MEM} SERVER_CPUS=${process.env.SERVER_CPUS} ` +
    '(bench/lane.sh: --memory = --memory-swap, --cpus; what Docker applied is in runtime.container; before ANU-70: --memory 4g), ' +
    'storage.data_home bind-mounted from bench/greptimedb/.data/[<run id>/]<profile>-<variant> (bench/fair-store.mjs) (Docker Desktop virtiofs), emptied before each run, local fs storage (no object store). ' +
    "storage.copy_root=/data (env GREPTIMEDB_STANDALONE__STORAGE__COPY_ROOT): v1.2+ only allows server-side COPY from local paths below this root, so the read-only dataset mount is the root. region_engine.mito.scan_memory_limit=75% (bench/greptimedb/standalone.toml, a share of the container memory): the default 25% (1 GiB in the old 4 GB container) made every query on heavy data fail with \"Exceeded memory limit\". " +
    `[wal] sync_write=${syncWrite} (env GREPTIMEDB_STANDALONE__WAL__SYNC_WRITE; ${syncWrite ? 'non-default: the disk-synced variant' : 'the default'}). ` +
    'Result caches 0 (standalone.toml): selector_result_cache_size, range_result_cache_size, prefilter_result_cache_size, [region_engine.mito.index] result_cache_size. ' +
    `Effective config read from GET /config before the queries (the four caches and wal.sync_write checked, a mismatch stops the run): ${effective}. ` +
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
      'Page, SST-meta, vector and index content/metadata caches stay on (data caches).',
    caches_checked,
    disk: diskFields([ing.after_load, after_queries], { bytes: ing.disk,
      note: 'file lengths of every file under the data home after flush + compact, logs included (WAL, manifests, metadata and old files too)' }),
  }),
  ...runtimeFields({ laneFile: process.env.LANE_FILE }),
  ingest_seconds: ing.seconds, ingest_spans_per_sec: Math.round(truth.spans / ing.seconds), raw_bytes: truth.bytes, queries,
}, null, 1));
console.log('wrote', file);
await c.end();
exitOnWrong(queries);
