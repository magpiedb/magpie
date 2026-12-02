// OpenObserve v1.2.0, one logs stream "spans", full_text_search_keys = input,output (tantivy inverted index), JSON ingest API.
// usage: node bench/openobserve/run.mjs ingest|query <profile> [variant=fts]   (server started by run.sh)
import fs from 'node:fs';
import path from 'node:path';
import readline from 'node:readline';
import { execFileSync } from 'node:child_process';
import { resultFile as fairResultFile, checkQ4Trace, useQ4Ref, fairFields, exitOnWrong } from '../fair.mjs';

const [mode, profile = 'dev', variant = 'fts'] = process.argv.slice(2);
if (variant !== 'fts') throw new Error(`unknown variant ${variant}`);
const root = path.resolve(import.meta.dirname, '../..');
const dataDir = path.join(root, 'data', profile);
const ooData = path.join(import.meta.dirname, '.data');
const stateFile = path.join(ooData, `.${profile}-${variant}.ingest.json`);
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
// start/end in microseconds, covers every span.
const search = async (sql, size = 100) => (await call('/api/default/_search', 'POST', JSON.stringify({
  query: { sql, start_time: 1e15, end_time: 2e15, from: 0, size } }))).hits;
const q = s => s.replaceAll("'", "''"); // SQL string literal
const du = p => Number(execFileSync('du', ['-sk', p]).toString().split('\t')[0]) * 1024;
const countFiles = () => Number(execFileSync('sh', ['-c', `find "${ooData}/stream" "${ooData}/wal/files" -type f 2>/dev/null | wc -l`]).toString());
const walPending = () => Number(execFileSync('sh', ['-c', `find "${ooData}/wal/files" -type f 2>/dev/null | wc -l`]).toString());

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
  // The load ends at the later of: the first poll where count and WAL were right (and stayed right), the last change of the file count.
  // Both are measured moments (2 s polls); the 30 s of quiet that proves it are not counted. No API says "flushed and compacted" in
  // v1.2.0, so the file system is the check. A load that never gets the right count fails the run.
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
  const seconds = (Math.max(readyAt, stableSince) - wall0) / 1000;
  if (n !== truth.spans) throw new Error(`loaded ${n} spans, truth says ${truth.spans}`);
  // disk = parquet + index + WAL + metadata; excludes the 60 MB GeoIP db and the result cache.
  const live = du(path.join(ooData, 'stream')); // parquet + .ttv index files
  const disk = live + du(path.join(ooData, 'wal')) + du(path.join(ooData, 'db'));
  const parquet = Number(execFileSync('sh', ['-c', `find "${ooData}/stream" -name '*.parquet' | wc -l`]).toString());
  const ttv = Number(execFileSync('sh', ['-c', `find "${ooData}/stream" -name '*.ttv' | wc -l`]).toString());
  fs.writeFileSync(stateFile, JSON.stringify({ seconds, disk, live, parquet, ttv }));
  console.log(JSON.stringify({ engine: 'openobserve', variant, profile, ingest_seconds: +seconds.toFixed(2), disk_GB: +(disk / 1e9).toFixed(3), parquet_files: parquet, index_files: ttv }));
  process.exit(0);
}

// ---- query mode ----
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
const Q = {
  Q1: async () => {
    const [r] = await search(`select count(*) c from spans where ${word(RARE)}`);
    return [r.c === truth.q1_rare_spans, `count=${r.c}`];
  },
  Q2: async () => {
    const r = await search(`select spanid, startedat from spans where ${word(COMMON)} order by startedat desc, spanid asc limit 50`, 50);
    return [same(r.map(x => x.spanid), truth.q2_newest50), `rows=${r.length}`];
  },
  Q3: async () => {
    const [r] = await search(`select count(*) c from spans where ${phrase(PHRASE)}`);
    return [r.c === truth.q3_phrase_spans, `count=${r.c}`];
  },
  Q4: async () => {
    const times = [], got = [];
    let ok = true, bytes = 0, why = '';
    for (const t of truth.q4_traces) {
      const t0 = process.hrtime.bigint();
      const r = await search(`select * from spans where traceid = '${q(t.traceId)}'`, 10000);
      for (const x of r) bytes += x.input.length + x.output.length;
      times.push(ms(t0));
      got.push([r, t]);
    }
    for (const [r, t] of got) { // outside the timed part: all 14 fields (the server lowercases field names and drops null fields)
      const [good, w] = checkQ4Trace(r.map(x => Object.fromEntries(FIELDS.map(k => [k, x[k.toLowerCase()]]))), t);
      if (!good && ok) why = w;
      ok &&= good;
    }
    times.sort((a, b) => a - b);
    return [ok, `payload_chars=${bytes}${why && ' ' + why}`, times[times.length >> 1]];
  },
  Q5: async () => {
    const r = await search(`select traceid, startedat from spans where spantype = 'agent_run' and userid = '${q(Q5_USER)}' order by startedat desc, traceid asc limit 50`, 50);
    return [same(r.map(x => x.traceid), truth.q5_newest50), `rows=${r.length}`];
  },
  Q6: async () => {
    const r = await search(`select model, sum(inputtokens + outputtokens) n from spans where spantype = 'model_generation' and startedat >= ${AGG_FROM} group by model`);
    const got = Object.fromEntries(r.map(x => [x.model, Number(x.n)]));
    return [Object.entries(truth.q6_tokens_by_model).every(([k, v]) => got[k] === v) && r.length === Object.keys(truth.q6_tokens_by_model).length, `groups=${r.length}`];
  },
  Q7: async () => {
    const m = `from spans where spantype = 'agent_run'
      and traceid in (select traceid from spans where spantype = 'tool_call' and error is not null)
      and traceid in (select traceid from spans where spantype = 'model_generation' and model = '${q(Q7_MODEL)}')`;
    const [n] = await search(`select count(*) c ${m}`);
    const r = await search(`select traceid, startedat ${m} order by startedat desc, traceid asc limit 50`, 50);
    return [n.c === truth.q7_traces && same(r.map(x => x.traceid), truth.q7_newest50), `count=${n.c}`];
  },
  Q8: async () => {
    const [r] = await search(`select count(*) c from spans where ${word(COMMON)} and spantype = 'tool_call' and startedat >= ${AGG_FROM}`);
    return [r.c === truth.q8_spans, `count=${r.c}`];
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
queries.Q3.note += '; match_all = AND of the 3 whole words (any order), then str_match = literal case-sensitive substring of the raw input/output: exact for this data (truth counts substrings too), not a token phrase query';
// The version the server reports: GET /api/{org}/config (src/api/management/src/request/status/mod.rs at v1.2.0, ConfigResponse.version).
let version = null;
try { version = (await call('/api/default/config', 'GET')).version ?? null; } catch (e) { console.error('version not read:', e.message); }
fs.writeFileSync(resultFile, JSON.stringify({
  engine: 'openobserve', variant, profile, version,
  settings: `Docker ${process.env.IMAGE ?? 'public.ecr.aws/zinclabs/openobserve:v1.2.0'}, new container per run, --memory ${process.env.MEM || '4g'}, single node, local disk mode (no object storage), data bind-mounted from bench/openobserve/.data (emptied before each run). ` +
    'Non-default env: ZO_INGEST_ALLOWED_UPTO=100000 and ZO_INGEST_ALLOWED_IN_FUTURE=100000 (hours; default accepts only the last 5 h / next 24 h, spans are Oct-Nov 2026); ' +
    'ZO_MAX_FILE_RETENTION_TIME=10 (s; default 600 keeps rows in WAL up to 10 min before parquet + index are written, 10 shortens the flush wait; smaller files may mean more file and index overhead until compaction). ' +
    'ZO_WAL_FSYNC_DISABLED=false (default true = no fsync); ZO_RESULT_CACHE_ENABLED=false; ZO_INVERTED_INDEX_RESULT_CACHE_ENABLED=false (the v1.2.0 default, set explicitly). ' +
    'Env names and defaults: src/config/src/config.rs at tag v1.2.0 (https://raw.githubusercontent.com/openobserve/openobserve/v1.2.0/src/config/src/config.rs). ' +
    'Defaults kept: ZO_ENABLE_INVERTED_INDEX=true, ZO_PAYLOAD_LIMIT=200MB, ZO_FEATURE_QUERY_REMOVE_FILTER_WITH_INDEX=true (the index answer of match_all is final, no raw recheck), ' +
    'ZO_INVERTED_INDEX_MIN_TOKEN_LENGTH=2 / MAX=64 (bytes; the code takes max(env, 2), so a one-letter word is never indexed and cannot be made so: no needle here is one letter). ' +
    'Tokenizer (src/config/src/tantivy/tokenizer/o2_tokenizer.rs at v1.2.0): split on every non-ASCII-alphanumeric character, lowercase, no stop words, no stemmer; camelCase words also give their parts at ingest. ' +
    'Stream "spans" (logs): full_text_search_keys=[input,output] (tantivy inverted index, .ttv files), index_fields=[traceid,userid,spantype,model,spanid]. ' +
    '_timestamp = startedAt*1000 (us); startedAt kept as a field. Field names are lowercased by the server; null fields (error, model, parentSpanId) are dropped, so error IS NOT NULL works. ' +
    'Ingest: POST /api/default/_json in ~8 MB batches, one writer; ingest_seconds ends at the later of (a) the first poll where all rows were queryable and the WAL dir was empty (parquet + .ttv written) and (b) the last change of the file count, proved by 30 s with no change (those 30 s are not counted; 2 s polls). ' +
    `Files: ${ing.parquet} parquet, ${ing.ttv} .ttv index. disk_bytes = du of stream/ + wal/ + db/ (excludes 60 MB GeoIP db and result cache). ` +
    "Word = match_all('w'): the AND of whole lowercase tokens over input+output in the inverted index (src/search/src/index/condition.rs at v1.2.0); a file where the index matches over 35% of rows is read without it, and then match_all is a case-insensitive substring check: same rows for these needles, which never sit inside another word. " +
    "Phrase: no phrase operator, so Q3 = match_all(phrase) AND (str_match(input, phrase) OR str_match(output, phrase)): the three words anywhere, then a literal case-sensitive substring of the raw field; the DECOY order does not match. It is exact against the truth, which counts substrings per span too; it is not a token phrase query. " +
    'Quirk: ORDER BY startedat is wrong unless startedat is also in the SELECT list (sorted by spanid instead), so Q2/Q5/Q7 select it too. Q7: SQL IN-subqueries on traceid. Queries via POST /api/default/_search with start_time/end_time covering all data; run after a container restart; cold_ms: OS file cache may be warm.',
  ingest_seconds: ing.seconds, ingest_spans_per_sec: Math.round(truth.spans / ing.seconds), disk_bytes: ing.disk, raw_bytes: truth.bytes,
  ...fairFields({
    durability: 'disk-synced',
    durability_note: 'ZO_WAL_FSYNC_DISABLED=false: the WAL writer calls sync_data after each write (src/wal/src/writer.rs at v1.2.0), and the logs ingest awaits that write before it returns (src/core/src/logs/mod.rs); ' +
      'that the HTTP answer comes after it was read in the code, not tested. The fsync runs in the Linux VM of Docker Desktop on a virtiofs bind mount of a macOS folder; whether the host then does a full flush (F_FULLFSYNC) was not checked.',
    caches_off: 'ZO_RESULT_CACHE_ENABLED=false (query result cache) and ZO_INVERTED_INDEX_RESULT_CACHE_ENABLED=false (tantivy result cache; turned off by its switch, not by a 0 limit, which the code replaces with 10000: config.rs at v1.2.0). ' +
      'Not changed: ZO_FEATURE_QUERY_STREAMING_AGGS (an aggregation cache, default true) is used only for requests with streaming_output (src/search/src/datafusion/optimizer/context.rs), which this harness does not send. ' +
      'Kept on: OS file cache, index footer and file stat caches (index structures, not answers).',
    disk_live_bytes: ing.live ?? null,
    disk_store_bytes: ing.disk,
    disk_note: 'Measured after the load settled, with du on the macOS host (allocated blocks). live = stream/ (parquet data files + .ttv inverted index files). store = live + wal/ + db/ (metadata). Not counted: the GeoIP database and cache dirs.',
  }),
  queries,
}, null, 1));
exitOnWrong(queries);
