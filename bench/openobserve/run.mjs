// OpenObserve v1.2.0, one logs stream "spans", full_text_search_keys = input,output (tantivy inverted index), JSON ingest API.
// usage: node bench/openobserve/run.mjs ingest|query <profile> [variant=fts]   (server started by run.sh)
import fs from 'node:fs';
import path from 'node:path';
import readline from 'node:readline';
import { execFileSync } from 'node:child_process';

const [mode, profile = 'dev', variant = 'fts'] = process.argv.slice(2);
if (variant !== 'fts') throw new Error(`unknown variant ${variant}`);
const root = path.resolve(import.meta.dirname, '../..');
const dataDir = path.join(root, 'data', profile);
const ooData = path.join(import.meta.dirname, '.data');
const stateFile = path.join(ooData, `.${profile}-${variant}.ingest.json`);
const resultFile = path.join(root, 'results', `openobserve-${variant}-${profile}.json`);
const truth = JSON.parse(fs.readFileSync(path.join(dataDir, 'truth.json'), 'utf8'));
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
  const t0 = process.hrtime.bigint();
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
  let last = -1, stableSince = Date.now();
  for (;;) {
    let c = -1;
    try { c = (await search('select count(*) c from spans', 1))[0]?.c ?? -1; } catch {}
    const f = countFiles();
    if (f !== last) { last = f; stableSince = Date.now(); }
    if (c === truth.spans && walPending() === 0 && Date.now() - stableSince > 30000) break;
    if (Date.now() - stableSince > 1800000) throw new Error(`never settled: count=${c} files=${f}`);
    await sleep(2000);
  }
  const seconds = ms(t0) / 1000 - 30; // minus the 30 s stability window
  if (n !== truth.spans) throw new Error(`loaded ${n} spans, truth says ${truth.spans}`);
  // disk = parquet + index + WAL + metadata; excludes the 60 MB GeoIP db and the result cache.
  const disk = du(path.join(ooData, 'stream')) + du(path.join(ooData, 'wal')) + du(path.join(ooData, 'db'));
  const parquet = Number(execFileSync('sh', ['-c', `find "${ooData}/stream" -name '*.parquet' | wc -l`]).toString());
  const ttv = Number(execFileSync('sh', ['-c', `find "${ooData}/stream" -name '*.ttv' | wc -l`]).toString());
  fs.writeFileSync(stateFile, JSON.stringify({ seconds, disk, parquet, ttv }));
  console.log(JSON.stringify({ engine: 'openobserve', variant, profile, ingest_seconds: +seconds.toFixed(2), disk_GB: +(disk / 1e9).toFixed(3), parquet_files: parquet, index_files: ttv }));
  process.exit(0);
}

// ---- query mode ----
const same = (a, b) => JSON.stringify(a) === JSON.stringify(b);
// Word: match_all(w) = full-text match over the FTS keys (input, output) using the inverted index.
// Substring = whole word is true for this data (needles never sit inside another word).
const word = w => `match_all('${q(w)}')`;
const phrase = p => `match_all('${q(p)}') and (str_match(input, '${q(p)}') or str_match(output, '${q(p)}'))`; // no native phrase op: exact substring check on top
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
    const times = [];
    let ok = true, bytes = 0;
    for (const t of truth.q4_traces) {
      const t0 = process.hrtime.bigint();
      const r = await search(`select * from spans where traceid = '${q(t.traceId)}'`, 10000);
      for (const x of r) bytes += x.input.length + x.output.length;
      times.push(ms(t0));
      ok &&= r.length === t.spans;
    }
    times.sort((a, b) => a - b);
    return [ok, `payload_chars=${bytes}`, times[times.length >> 1]];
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
const version = 'v1.2.0';
fs.writeFileSync(resultFile, JSON.stringify({
  engine: 'openobserve', variant, profile, version,
  settings: `Docker public.ecr.aws/zinclabs/openobserve:${version}, --memory ${process.env.MEM || '4g'}, single node, local disk mode (no object storage), data bind-mounted from bench/openobserve/.data. ` +
    'Non-default env: ZO_INGEST_ALLOWED_UPTO=100000 and ZO_INGEST_ALLOWED_IN_FUTURE=100000 (hours; default accepts only the last 5 h / next 24 h, spans are Oct-Nov 2026); ' +
    'ZO_MAX_FILE_RETENTION_TIME=10 (s; default 600 keeps rows in WAL up to 10 min before parquet + index are written, 10 shortens the flush wait). ' +
    'ZO_RESULT_CACHE_ENABLED=false (no saved answers: every run is computed; other engines have no result cache on). Defaults kept: ZO_ENABLE_INVERTED_INDEX=true, ZO_PAYLOAD_LIMIT=200MB, inverted index token length 2..64. ' +
    'Stream "spans" (logs): full_text_search_keys=[input,output] (tantivy inverted index, .ttv files), index_fields=[traceid,userid,spantype,model,spanid]. ' +
    '_timestamp = startedAt*1000 (us); startedAt kept as a field. Field names are lowercased by the server; null fields (error, model, parentSpanId) are dropped, so error IS NOT NULL works. ' +
    'Ingest: POST /api/default/_json in ~8 MB batches, one writer; ingest_seconds ends when all rows are queryable, WAL is empty (parquet + .ttv written) and the file count was stable 30 s (that 30 s is subtracted). ' +
    `Files: ${ing.parquet} parquet, ${ing.ttv} .ttv index. disk_bytes = du of stream/ + wal/ + db/ (excludes 60 MB GeoIP db and result cache). ` +
    "Word = match_all('w') (FTS over input+output via inverted index); substring = whole word holds for this data because needles never sit inside another word. " +
    "Phrase: no native phrase operator in match_all, so Q3 = match_all(phrase) AND (str_match(input, phrase) OR str_match(output, phrase)), exact substring; DECOY order does not match. " +
    'Quirk: ORDER BY startedat is wrong unless startedat is also in the SELECT list (sorted by spanid instead), so Q2/Q5/Q7 select it too. Q7: SQL IN-subqueries on traceid. Queries via POST /api/default/_search with start_time/end_time covering all data; run after a container restart; cold_ms: OS file cache may be warm; OpenObserve result cache may serve repeat runs (warm).',
  ingest_seconds: ing.seconds, ingest_spans_per_sec: Math.round(truth.spans / ing.seconds), disk_bytes: ing.disk, raw_bytes: truth.bytes, queries,
}, null, 1));
