// OpenObserve v1.2.0, one logs stream "spans", full_text_search_keys = input,output (tantivy inverted index), JSON ingest API.
// usage: node bench/openobserve/run.mjs ingest|query <profile> [variant=fts]   (server started by run.sh)
import fs from 'node:fs';
import path from 'node:path';
import readline from 'node:readline';
import { execFileSync } from 'node:child_process';
import { resultFile as fairResultFile, runQueries, sameSums, checkQ4Trace, useQ4Ref, fairFields, runtimeFields, checkSettings, exitOnWrong } from '../fair.mjs';
import { snapshot, diskFields, variantPaths, restPlan } from '../fair-disk.mjs';

const [mode, profile = 'dev', variant = 'fts'] = process.argv.slice(2);
if (variant !== 'fts') throw new Error(`unknown variant ${variant}`);
const root = path.resolve(import.meta.dirname, '../..');
const dataDir = path.join(root, 'data', profile);
// The store of this variant = the bind mount of ZO_DATA_DIR (run.sh). The state file is outside it.
const { store: ooData, state: stateFile } = variantPaths(import.meta.dirname);
const resultFile = fairResultFile(`openobserve-${variant}-${profile}.json`);
const truth = JSON.parse(fs.readFileSync(path.join(dataDir, 'truth.json'), 'utf8'));
useQ4Ref(dataDir); // the reference of the Q4 value check (bench/q4-ref.mjs)
const { RARE, COMMON, PHRASE } = truth.needles;
const { AGG_FROM, Q5_USER, Q7_MODEL } = truth.params;
const ms = t0 => Number(process.hrtime.bigint() - t0) / 1e6;
const sleep = t => new Promise(r => setTimeout(r, t));

const BASE = 'http://localhost:15080';
const AUTH = 'Basic ' + Buffer.from('bench@example.com:Bench#Pass123').toString('base64');
const call = async (url, method, body) => {
  const r = await fetch(BASE + url, { method, headers: { authorization: AUTH, 'content-type': 'application/json' }, body });
  const text = await r.text();
  if (!r.ok) throw new Error(`${method} ${url} -> ${r.status} ${text.slice(0, 300)}`);
  return JSON.parse(text);
};
// start/end in microseconds, covers every span. A partial answer (is_partial: a timeout or a part of the files not searched) or a
// function error is an error, never a time (Response in src/config/src/meta/search.rs at v1.2.0).
const search = async (sql, size = 100) => {
  const r = await call('/api/default/_search', 'POST', JSON.stringify({ query: { sql, start_time: 1e15, end_time: 2e15, from: 0, size } }));
  if (r.is_partial || r.function_error?.length) throw new Error(`partial answer: is_partial=${r.is_partial}, function_error=${JSON.stringify(r.function_error)}`);
  return r.hits;
};
const q = s => s.replaceAll("'", "''"); // SQL string literal
const du = p => Number(execFileSync('du', ['-sk', p]).toString().split('\t')[0]) * 1024;
const countFiles = () => Number(execFileSync('sh', ['-c', `find "${ooData}/stream" "${ooData}/wal/files" -type f 2>/dev/null | wc -l`]).toString());
const walPending = () => Number(execFileSync('sh', ['-c', `find "${ooData}/wal/files" -type f 2>/dev/null | wc -l`]).toString());

// ---- Disk (bench/fair-disk.mjs) ----
// W by kind, paths relative to ZO_DATA_DIR (default sub-folders: config.rs at v1.2.0, ZO_DATA_WAL_DIR ... ZO_MMDB_DATA_DIR).
// mmdb/ (the GeoIP databases) stays 'other'.
const RULES = [[/^wal\//, 'wal'], [/^stream\//, 'data'], [/^db\//, 'metadata'], [/^cache\//, 'cache'], [/^tmp\//, 'temp']];
const BOUNDARY = 'one root: the store of this variant = ZO_DATA_DIR /data (wal/, stream/, db/, cache/, tmp/, mmdb/). ' +
  'Outside on purpose: the server logs, which go to stdout (ZO_LOG_FILE_DIR empty, config.rs at v1.2.0), and the image.';
// L, a PROXY (exact: false): the stream's stats, compressed_size + index_size + mindex_size, the sums of the file_list rows of the
// stream's files (StreamStats, src/config/src/meta/stream.rs at v1.2.0). The API gives them in MiB (bytes / SIZE_IN_MB =
// 1048576: transform_stats in src/stream/src/lib.rs, src/config/src/config.rs), so * 1048576 gives the bytes back. They are not
// file lengths stat'ed on disk: v1.2.0 has no API that lists the stream's live files, and a whole-folder sum would count old
// files too. After a compaction they lag until the next stats run. Read from the running server after the load; W and A
// are measured by `rest` with the container stopped.
const streamStats = async () => (await call('/api/default/streams/spans/schema?type=logs', 'GET')).stats;
const loadPlan = async () => {
  const s = await streamStats();
  const published = s?.doc_num !== truth.spans ? { bytes: null, reason: `the stream stats count ${s?.doc_num} spans, the truth ${truth.spans}: not current (stats interval)` }
    : { bytes: Math.round((s.compressed_size + s.index_size + (s.mindex_size ?? 0)) * 1048576), exact: false,
      method: 'PROXY: stream stats compressed_size + index_size + mindex_size (GET /api/default/streams/spans/schema, MiB * 1048576): the file_list sizes of the stream, not stat\'ed files',
      cross_check: { doc_num: s.doc_num, file_num: s.file_num, storage_size_mib: s.storage_size, compressed_size_mib: s.compressed_size, index_size_mib: s.index_size, mindex_size_mib: s.mindex_size ?? null } };
  return restPlan({ roots: [ooData], rules: RULES, published, boundary: BOUNDARY });
};

if (mode === 'ingest') {
  const t0 = process.hrtime.bigint(), wall0 = Date.now();
  // Stream settings must exist before data arrives so every file gets the inverted index. Names are lowercased by the server.
  await call('/api/default/streams/spans?type=logs', 'POST', JSON.stringify({
    fields: [{ name: 'input', type: 'Utf8' }, { name: 'output', type: 'Utf8' }],
    settings: { full_text_search_keys: ['input', 'output'], index_fields: ['traceid', 'userid', 'spantype', 'model', 'spanid'] } }));
  const rl = readline.createInterface({ input: fs.createReadStream(path.join(dataDir, 'spans.ndjson'), { highWaterMark: 8 << 20 }), crlfDelay: Infinity });
  let n = 0, batch = [], size = 0;
  const flush = async () => {
    if (!batch.length) return;
    const r = await call('/api/default/spans/_json', 'POST', '[' + batch.join(',') + ']');
    const bad = r.status.reduce((a, s) => a + s.failed, 0);
    if (bad) throw new Error(`ingest failed rows: ${JSON.stringify(r).slice(0, 300)}`);
    batch = []; size = 0;
  };
  for await (const line of rl) { // streamed: heavy is 4.8 GB
    if (!line) continue;
    const o = JSON.parse(line);
    o._timestamp = o.startedAt * 1000; // microseconds; startedAt (ms) stays as its own field
    const s = JSON.stringify(o);
    batch.push(s); size += s.length; n++;
    if (size > 8 << 20) await flush();
  }
  await flush();
  // Wait: all rows queryable, WAL empty (parquet + .ttv index files written to stream/), file count stable for 30 s (compaction quiet).
  // The load ends when this wait ends: ingest_seconds covers the whole settling wait, the 30 s of quiet that prove it too (before
  // ANU-70 it ended at an earlier measured moment that the wait only knew later, so the stored time stopped before readiness was
  // known). No API says "flushed and compacted" in v1.2.0, so the file system is the check. 2 s polls. A load that never gets the
  // right count fails the run.
  let last = -1, stableSince = Date.now(), readyAt = null, c = -1;
  for (;;) {
    c = -1;
    try { c = (await search('select count(*) c from spans', 1))[0]?.c ?? -1; } catch {}
    const f = countFiles();
    if (f !== last) { last = f; stableSince = Date.now(); }
    if (c === truth.spans && walPending() === 0) readyAt ??= Date.now(); else readyAt = null;
    if (readyAt !== null && Date.now() - stableSince > 30000) break;
    if (Date.now() - stableSince > 1800000 || Date.now() - wall0 > 4 * 3600e3) throw new Error(`never settled: count=${c} (truth ${truth.spans}) wal_files=${walPending()} files=${f}`);
    await sleep(2000);
  }
  const seconds = ms(t0) / 1000; // the timer stops here, after the whole settling wait
  if (n !== truth.spans) throw new Error(`loaded ${n} spans, truth says ${truth.spans}`);
  // The legacy disk_bytes, as before: du of stream/ (parquet + .ttv) + wal/ + db/; excludes the GeoIP db and the caches.
  const disk = du(path.join(ooData, 'stream')) + du(path.join(ooData, 'wal')) + du(path.join(ooData, 'db'));
  const parquet = Number(execFileSync('sh', ['-c', `find "${ooData}/stream" -name '*.parquet' | wc -l`]).toString());
  const ttv = Number(execFileSync('sh', ['-c', `find "${ooData}/stream" -name '*.ttv' | wc -l`]).toString());
  // L needs stream stats that count every span (W and A are measured at rest by `rest`): the server writes them
  // from file_list every ZO_CALCULATE_STATS_INTERVAL (default 600 s) and caches them every max(60 s, that)
  // (src/jobs/src/job/stats.rs at v1.2.0). Wait for them outside every timer, at most 21 min. Stats that never count every
  // span give L = null with the reason, not a guess.
  const w0 = Date.now();
  while ((await streamStats())?.doc_num !== truth.spans && Date.now() - w0 < 21 * 60e3) await sleep(10000);
  const stats_wait_seconds = (Date.now() - w0) / 1000;
  const rest = await loadPlan();
  fs.writeFileSync(stateFile, JSON.stringify({ seconds, disk, parquet, ttv, stats_wait_seconds, rest, load_pid: process.pid }, null, 1));
  console.log(JSON.stringify({ engine: 'openobserve', variant, profile, ingest_seconds: +seconds.toFixed(2), disk_GB: +(disk / 1e9).toFixed(3), parquet_files: parquet, index_files: ttv, stats_wait_seconds }));
  process.exit(0);
}

// ---- query mode ----
if (!process.env.LANE_FILE) throw new Error('LANE_FILE is not set: run bench/openobserve/run.sh (bench/lane.sh)');
const same = (a, b) => JSON.stringify(a) === JSON.stringify(b);
// What v1.2.0 does (source at tag v1.2.0, src/search/src/index/condition.rs and src/config/src/tantivy/tokenizer/o2_tokenizer.rs):
// match_all(w) = the text cut into tokens (split on every non-ASCII-alphanumeric character, lowercase, tokens of 2..64 bytes), each token a
// term query on the tantivy index of the full-text fields, AND of all terms. So one word = a whole-word match. When a file's index matches
// more than 35% of its rows (ZO_INVERTED_INDEX_SKIP_THRESHOLD), that file is read without the index and match_all is a case-insensitive
// substring check (ILIKE '%w%'): for these needles, which never sit inside another word, both give the same rows.
const word = w => `match_all('${q(w)}')`;
// Phrase: no phrase operator. match_all('a b c') = spans that have the three words anywhere (any order: the DECOY order matches too), then
// str_match(field, 'a b c') = a literal, case-sensitive substring check of the raw field (memchr), which drops the DECOY. The truth
// (bench/gen.mjs) also counts with a substring check (includes) per span, so the count is exact for this data; it is not a token phrase
// query (it would miss "a  b c" with two spaces or "a, b c", which the data does not have).
const phrase = p => `match_all('${q(p)}') and (str_match(input, '${q(p)}') or str_match(output, '${q(p)}'))`;
const FIELDS = ['traceId', 'userId', 'spanId', 'parentSpanId', 'name', 'spanType', 'model', 'startedAt', 'endedAt',
  'inputTokens', 'outputTokens', 'error', 'input', 'output'];
// Each query builds its answer inside the timed part and returns its check (bench/fair.mjs runQueries).
const Q = {
  Q1: async () => {
    const [r] = await search(`select count(*) c from spans where ${word(RARE)}`);
    return () => [r.c === truth.q1_rare_spans, `count=${r.c}`];
  },
  Q2: async () => {
    const ids = (await search(`select spanid, startedat from spans where ${word(COMMON)} order by startedat desc, spanid asc limit 50`, 50)).map(x => x.spanid);
    return () => [same(ids, truth.q2_newest50), `rows=${ids.length}`];
  },
  Q3: async () => {
    const [r] = await search(`select count(*) c from spans where ${phrase(PHRASE)}`);
    return () => [r.c === truth.q3_phrase_spans, `count=${r.c}`];
  },
  Q4: async () => {
    const times = [], got = [];
    let bytes = 0;
    for (const t of truth.q4_traces) {
      const t0 = process.hrtime.bigint();
      // The answer is built inside the timer: the server lowercases field names and drops null fields, so each span is
      // mapped back to the 14 fields here.
      const spans = (await search(`select * from spans where traceid = '${q(t.traceId)}'`, 10000))
        .map(x => Object.fromEntries(FIELDS.map(k => [k, x[k.toLowerCase()]])));
      for (const x of spans) bytes += x.input.length + x.output.length;
      times.push(ms(t0));
      got.push([spans, t]);
    }
    times.sort((a, b) => a - b);
    return { ms: times[times.length >> 1], check: () => {
      let ok = true, why = '';
      for (const [spans, t] of got) { // outside the timed part: only the compare of all 14 fields with the data
        const [good, w] = checkQ4Trace(spans, t);
        if (!good && ok) why = w;
        ok &&= good;
      }
      return [ok, `payload_chars=${bytes}${why && ' ' + why}`];
    } };
  },
  Q5: async () => {
    const ids = (await search(`select traceid, startedat from spans where spantype = 'agent_run' and userid = '${q(Q5_USER)}' order by startedat desc, traceid asc limit 50`, 50)).map(x => x.traceid);
    return () => [same(ids, truth.q5_newest50), `rows=${ids.length}`];
  },
  Q6: async () => {
    const r = await search(`select model, sum(inputtokens + outputtokens) n from spans where spantype = 'model_generation' and startedat >= ${AGG_FROM} group by model`);
    const got = Object.fromEntries(r.map(x => [x.model, Number(x.n)]));
    return () => [sameSums(got, r.length, truth.q6_tokens_by_model), `groups=${r.length}`];
  },
  Q7: async () => {
    const m = `from spans where spantype = 'agent_run'
      and traceid in (select traceid from spans where spantype = 'tool_call' and error is not null)
      and traceid in (select traceid from spans where spantype = 'model_generation' and model = '${q(Q7_MODEL)}')`;
    const [n] = await search(`select count(*) c ${m}`);
    const ids = (await search(`select traceid, startedat ${m} order by startedat desc, traceid asc limit 50`, 50)).map(x => x.traceid);
    return () => [n.c === truth.q7_traces && same(ids, truth.q7_newest50), `count=${n.c}`];
  },
  Q8: async () => {
    const [r] = await search(`select count(*) c from spans where ${word(COMMON)} and spantype = 'tool_call' and startedat >= ${AGG_FROM}`);
    return () => [r.c === truth.q8_spans, `count=${r.c}`];
  },
};

// The caches, checked before the first timed query (a mismatch throws: no time is taken). v1.2.0 has no endpoint that returns
// ZO_RESULT_CACHE_ENABLED or ZO_INVERTED_INDEX_RESULT_CACHE_ENABLED: GET /api/{org}/config (zo_config) has only
// streaming_aggregation_enabled (= ZO_FEATURE_QUERY_STREAMING_AGGS), and config_runtime, which dumps the whole config, has no
// route (src/api/management/src/request/status/mod.rs, src/api/http/src/handler/http/router/mod.rs at v1.2.0). So:
//   server:         streaming_aggregation_enabled read from the server;
//   counters:       GET /node/status (cache_status, root only): the entries of the disk result cache, the aggregation cache and the
//                   inverted-index (tantivy) result cache, 0 before the queries and still 0 after them (a cache that is on fills);
//   container_env:  the env Docker gave the container (docker inspect), the best available evidence of the two switches: set,
//                   not read back from the server.
const cacheCounters = async () => {
  const s = await call('/node/status', 'GET');
  return { result_cache_items: s.FILE_DATA?.disk?.result_cache?.items, aggregation_cache_items: s.FILE_DATA?.disk?.aggregation_cache?.items,
    inverted_index_result_cache_files: s.INVERTED_INDEX?.result_cache?.file_num };
};
const NO_ENTRIES = { result_cache_items: 0, aggregation_cache_items: 0, inverted_index_result_cache_files: 0 };
const CACHE_ENV = { ZO_RESULT_CACHE_ENABLED: 'false', ZO_INVERTED_INDEX_RESULT_CACHE_ENABLED: 'false', ZO_FEATURE_QUERY_STREAMING_AGGS: 'false' };
const container = JSON.parse(fs.readFileSync(process.env.LANE_FILE, 'utf8')).id; // only these three keys are read: the env holds the password
const env = Object.fromEntries(JSON.parse(execFileSync('docker', ['inspect', '-f', '{{json .Config.Env}}', container], { encoding: 'utf8' }))
  .map(e => [e.slice(0, e.indexOf('=')), e.slice(e.indexOf('=') + 1)]).filter(([k]) => k in CACHE_ENV));
const serverCfg = await call('/api/default/config', 'GET');
// streaming_aggregation_enabled is a field of the config answer only in an ENTERPRISE build (#[cfg(feature = "enterprise")]
// in ConfigResponse, src/api/management/src/request/status/mod.rs at v1.2.0); the pinned image is the open-source build
// (build_type "opensource", commit 511456cd; its answer has 96 keys and not this one, probe of 2026-12-05). When the key is
// there it must be false; when it is not, the build must be open source, and the evidence is the counters and the env.
const aggKey = 'streaming_aggregation_enabled' in (serverCfg ?? {});
if (aggKey) checkSettings({ streaming_aggregation_enabled: false }, serverCfg, 'openobserve GET /api/default/config');
else if (serverCfg?.build_type !== 'opensource') throw new Error(`openobserve GET /api/default/config: no streaming_aggregation_enabled, and the build is not open source (${serverCfg?.build_type})`);
const caches_checked = {
  server: { streaming_aggregation_enabled: aggKey ? serverCfg.streaming_aggregation_enabled : null, build_type: serverCfg?.build_type ?? null,
    version: serverCfg?.version ?? null, commit_hash: serverCfg?.commit_hash ?? null,
    ...(aggKey ? {} : { why_null: 'an open-source build has no such field (enterprise only at v1.2.0): the counters and the container env are the evidence' }) },
  counters_before_queries: checkSettings(NO_ENTRIES, await cacheCounters(), 'openobserve GET /node/status before the queries'),
  container_env: checkSettings(CACHE_ENV, env, 'openobserve container env (docker inspect)'),
  note: 'v1.2.0 has no endpoint that returns ZO_RESULT_CACHE_ENABLED or ZO_INVERTED_INDEX_RESULT_CACHE_ENABLED; container_env is the env Docker gave the container (docker inspect), ' +
    'not a value read from the server. The cache counters of GET /node/status were 0 before the queries and after them.',
};

// Q7 filters on `error is not null`. OpenObserve keeps no field that only ever held null: when no span of the data set has
// an error (real-wildchat: all 454,445 null, truth q7_traces 0), the stream schema has no `error` field and its SQL
// refuses the query ("unknown field 'error'", code 20004; untimed run of 2026-12-05). Read from the engine before any
// timer: then Q7 is unsupported on purpose (bench/AGENTS.md: never answered in the client), and the gate allows that only
// where the truth's Q7 count is 0 (bench/fair-manifest.mjs ALLOWED_UNSUPPORTED_IF).
const schemaFields = ((await call('/api/default/streams/spans/schema?type=logs', 'GET')).schema ?? []).map(f => f.name);
if (!schemaFields.includes('traceid')) throw new Error(`openobserve: the stream schema was not read (fields: ${schemaFields.length})`); // fail closed
const unsupported = schemaFields.includes('error') ? {} : { Q7: 'the stream schema has no field "error" (no span of this data set holds an error; OpenObserve keeps no all-null field) and its SQL refuses `error is not null`' };
const queries = await runQueries(Q, { unsupported });
caches_checked.counters_after_queries = checkSettings(NO_ENTRIES, await cacheCounters(), 'openobserve GET /node/status after the queries');
const ing = JSON.parse(fs.readFileSync(stateFile, 'utf8'));
const after_queries = snapshot({ phase: 'after-queries', roots: [ooData], rules: RULES,
  published: { bytes: null, reason: 'not measured after the queries' }, boundary: BOUNDARY });
queries.Q3.note += '; match_all = AND of the 3 whole words (any order), then str_match = literal case-sensitive substring of the raw input/output: exact for this data (truth counts substrings too), not a token phrase query';
// The version the server reports: GET /api/{org}/config (src/api/management/src/request/status/mod.rs at v1.2.0, ConfigResponse.version).
const version = serverCfg.version ?? null;
fs.writeFileSync(resultFile, JSON.stringify({
  engine: 'openobserve', variant, profile, version,
  settings: `Docker ${process.env.IMAGE} (OPENOBSERVE_IMAGE overrides; the doc and source links are for the pin v1.2.0), new container per run, server lane SERVER_MEM=${process.env.SERVER_MEM} SERVER_CPUS=${process.env.SERVER_CPUS} ` +
    '(bench/lane.sh: --memory = --memory-swap, --cpus; what Docker applied is in runtime.container; before ANU-70: --memory 4g), single node, local disk mode (no object storage), ' +
    'ZO_DATA_DIR bind-mounted from a fresh run root bench/openobserve/.data/run-XXXXXXXX/store (bench/lane.sh). ' +
    'Non-default env: ZO_INGEST_ALLOWED_UPTO=100000 and ZO_INGEST_ALLOWED_IN_FUTURE=100000 (hours; default accepts only the last 5 h / next 24 h, spans are Oct-Nov 2026); ' +
    'ZO_MAX_FILE_RETENTION_TIME=10 (s; default 600 keeps rows in WAL up to 10 min before parquet + index are written, 10 shortens the flush wait; smaller files may mean more file and index overhead until compaction; kept as before ANU-70: the default is a named variant for later). ' +
    'ZO_WAL_FSYNC_DISABLED=false (default true = no fsync); ZO_RESULT_CACHE_ENABLED=false; ZO_INVERTED_INDEX_RESULT_CACHE_ENABLED=false (the v1.2.0 default, set explicitly); ZO_FEATURE_QUERY_STREAMING_AGGS=false (default true). ' +
    'Env names and defaults: src/config/src/config.rs at tag v1.2.0 (https://raw.githubusercontent.com/openobserve/openobserve/v1.2.0/src/config/src/config.rs). ' +
    'Defaults kept: ZO_ENABLE_INVERTED_INDEX=true, ZO_PAYLOAD_LIMIT=200MB, ZO_FEATURE_QUERY_REMOVE_FILTER_WITH_INDEX=true (the index answer of match_all is final, no raw recheck), ' +
    'ZO_INVERTED_INDEX_MIN_TOKEN_LENGTH=2 / MAX=64 (bytes; the code takes max(env, 2), so a one-letter word is never indexed and cannot be made so: no needle here is one letter). ' +
    'Tokenizer (src/config/src/tantivy/tokenizer/o2_tokenizer.rs at v1.2.0): split on every non-ASCII-alphanumeric character, lowercase, no stop words, no stemmer; camelCase words also give their parts at ingest. ' +
    'Stream "spans" (logs): full_text_search_keys=[input,output] (tantivy inverted index, .ttv files), index_fields=[traceid,userid,spantype,model,spanid]. ' +
    '_timestamp = startedAt*1000 (us); startedAt kept as a field. Field names are lowercased by the server; null fields (error, model, parentSpanId) are dropped, so error IS NOT NULL works. ' +
    'Ingest: POST /api/default/_json in ~8 MB batches, one writer; ingest_seconds ends when the readiness wait ends: all rows queryable, the WAL dir empty (parquet + .ttv written) and the file count unchanged for 30 s (2 s polls); ' +
    'the whole wait is in the time, the 30 s of quiet that prove it too (before ANU-70 the time stopped at an earlier moment and left those 30 s out). ' +
    `Files: ${ing.parquet} parquet, ${ing.ttv} .ttv index. disk_bytes (legacy) = du of stream/ + wal/ + db/ (excludes the GeoIP db and the caches). ` +
    `The disk inventory after the load waited ${ing.stats_wait_seconds} s (outside every timer) for stream stats that count every span (its L is their proxy). ` +
    "Word = match_all('w'): the AND of whole lowercase tokens over input+output in the inverted index (src/search/src/index/condition.rs at v1.2.0); a file where the index matches over 35% of rows is read without it, and then match_all is a case-insensitive substring check: same rows for these needles, which never sit inside another word. " +
    "Phrase: no phrase operator, so Q3 = match_all(phrase) AND (str_match(input, phrase) OR str_match(output, phrase)): the three words anywhere, then a literal case-sensitive substring of the raw field; the DECOY order does not match. It is exact against the truth, which counts substrings per span too; it is not a token phrase query. " +
    'Quirk: ORDER BY startedat is wrong unless startedat is also in the SELECT list (sorted by spanid instead), so Q2/Q5/Q7 select it too. Q7: SQL IN-subqueries on traceid. Queries via POST /api/default/_search with start_time/end_time covering all data; run after a container restart; cold_ms: OS file cache may be warm.',
  ingest_seconds: ing.seconds, ingest_spans_per_sec: Math.round(truth.spans / ing.seconds), raw_bytes: truth.bytes,
  ...fairFields({
    durability: 'disk-synced',
    durability_note: 'ZO_WAL_FSYNC_DISABLED=false: the WAL writer calls sync_data after each write (src/wal/src/writer.rs at v1.2.0), and the logs ingest awaits that write before it returns (src/core/src/logs/mod.rs); ' +
      'that the HTTP answer comes after it was read in the code, not tested. The fsync runs in the Linux VM of Docker Desktop on a virtiofs bind mount of a macOS folder; whether the host then does a full flush (F_FULLFSYNC) was not checked.',
    caches_off: 'ZO_RESULT_CACHE_ENABLED=false (query result cache) and ZO_INVERTED_INDEX_RESULT_CACHE_ENABLED=false (tantivy result cache; turned off by its switch, not by a 0 limit, which the code replaces with 10000: config.rs at v1.2.0). ' +
      'ZO_FEATURE_QUERY_STREAMING_AGGS=false (an aggregation cache, default true; used only for requests with streaming_output, src/search/src/datafusion/optimizer/context.rs, which this harness does not send: off so no request shape can use it). ' +
      'Kept on: OS file cache, index footer and file stat caches (index structures, not answers).',
    caches_checked,
    disk: diskFields([ing.snap, after_queries], { bytes: ing.disk,
      note: 'du -sk (allocated KiB x 1024) on the macOS host of stream/ + wal/ + db/ after the load settled: not the caches, tmp/ or the GeoIP data' }),
  }),
  ...runtimeFields({ laneFile: process.env.LANE_FILE }),
  queries,
}, null, 1));
exitOnWrong(queries);
