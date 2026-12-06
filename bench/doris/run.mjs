// Apache Doris (all-in-one image: 1 FE + 1 BE). DUPLICATE KEY table, inverted indexes (english parser, phrase support).
// Load = Stream Load (HTTP PUT, json lines) straight to the BE. SQL = tiny MySQL-protocol client below (no npm deps).
// usage: node bench/doris/run.mjs ingest|query <profile> [variant=inverted]   (server started by run.sh)
import fs from 'node:fs';
import net from 'node:net';
import path from 'node:path';
import { execSync } from 'node:child_process';
import { resultFile as fairResultFile, errorNote, runQueries, sameSums, checkQ4Trace, useQ4Ref, fairFields, runtimeFields, checkSettings, exitOnWrong, dockerSyncNote, hostWord, dockerMountWord } from '../fair.mjs';
import { snapshot, diskFields, variantPaths, restPlan } from '../fair-disk.mjs';

const [mode, profile = 'dev', variant = 'inverted'] = process.argv.slice(2);
if (variant !== 'inverted') throw new Error(`unknown variant ${variant}`);
const root = path.resolve(import.meta.dirname, '../..');
const dataDir = path.join(root, 'data', profile);
// The store root: run.sh mounts be/, fe/, be-log/ and fe-log/ under it. The state and lane files are next to it, outside it.
const { store, state: stateFile, lane } = variantPaths(import.meta.dirname);
const resultFile = fairResultFile(`doris-${variant}-${profile}.json`);
const truth = JSON.parse(fs.readFileSync(path.join(dataDir, 'truth.json'), 'utf8'));
useQ4Ref(dataDir); // the reference of the Q4 value check (bench/q4-ref.mjs)
const { RARE, COMMON, PHRASE } = truth.needles;
const { AGG_FROM, Q5_USER, Q7_MODEL } = truth.params;
const ms = t0 => Number(process.hrtime.bigint() - t0) / 1e6;
const q = s => `'${String(s).replace(/\\/g, '\\\\').replace(/'/g, "\\'")}'`;
const du = p => Number(execSync(`du -sk ${JSON.stringify(p)}`).toString().split('\t')[0]) * 1024; // only for the legacy disk_bytes
const BE = 'http://127.0.0.1:18040';
const BE_AUTH = { Authorization: 'Basic ' + Buffer.from('root:').toString('base64') };
const sleep = t => new Promise(r => setTimeout(r, t));

// ---- minimal MySQL client: mysql_native_password with empty password (Doris root), COM_QUERY, text rows ----
class My {
  buf = Buffer.alloc(0); waiters = [];
  async connect(host, port) {
    this.s = net.connect(port, host); this.s.setNoDelay(true);
    this.s.on('data', d => { this.buf = Buffer.concat([this.buf, d]); this.pump(); });
    this.err = null; this.s.on('error', e => { this.err = e; this.pump(); });
    await new Promise((res, rej) => this.s.once('connect', res).once('error', rej));
    await this.packet(); // server greeting
    const flags = 0x1 | 0x200 | 0x8000 | 0x80000; // LONG_PASSWORD | PROTOCOL_41 | SECURE_CONNECTION | PLUGIN_AUTH
    const h = Buffer.alloc(32); h.writeUInt32LE(flags, 0); h.writeUInt32LE(0x1000000, 4); h[8] = 45;
    this.seq = 1;
    this.send(Buffer.concat([h, Buffer.from('root\0\0mysql_native_password\0')]));
    const r = await this.packet();
    if (r[0] !== 0) throw new Error('auth failed: ' + r.toString('latin1', 3));
  }
  pump() { const w = this.waiters.shift(); if (w) this.take(w) || this.waiters.unshift(w); }
  take(w) { // one logical packet (joins 0xffffff continuation frames)
    if (this.err) { w.rej(this.err); return true; }
    let off = 0; const parts = [];
    for (;;) {
      if (this.buf.length < off + 4) return false;
      const len = this.buf.readUIntLE(off, 3);
      if (this.buf.length < off + 4 + len) return false;
      parts.push(this.buf.subarray(off + 4, off + 4 + len)); this.seq = this.buf[off + 3] + 1; off += 4 + len;
      if (len < 0xffffff) break;
    }
    this.buf = this.buf.subarray(off); w.res(Buffer.concat(parts)); return true;
  }
  packet() { return new Promise((res, rej) => { const w = { res, rej }; if (!this.take(w)) this.waiters.push(w); }); }
  send(p) { const h = Buffer.alloc(4); h.writeUIntLE(p.length, 0, 3); h[3] = this.seq++; this.s.write(Buffer.concat([h, p])); }
  async query(sql) { // -> array of row objects (all values strings or null)
    this.seq = 0; this.send(Buffer.concat([Buffer.from([3]), Buffer.from(sql)]));
    const first = await this.packet();
    if (first[0] === 0xff) throw new Error(first.toString('utf8', 9));
    if (first[0] === 0x00) return [];
    const ncol = first[0], names = [];
    for (let i = 0; i < ncol; i++) { const p = await this.packet(); let o = 0; let s;
      for (let k = 0; k < 5; k++) { [s, o] = lenStr(p, o); } names.push(s); }
    await this.packet(); // EOF
    const rows = [];
    for (;;) {
      const p = await this.packet();
      if (p[0] === 0xfe && p.length < 9) break;
      if (p[0] === 0xff) throw new Error(p.toString('utf8', 9));
      const row = {}; let o = 0;
      for (const n of names) { if (p[o] === 0xfb) { row[n] = null; o++; } else { [row[n], o] = lenStr(p, o); } }
      rows.push(row);
    }
    return rows;
  }
}
function lenStr(p, o) {
  let n = p[o++];
  if (n === 0xfc) { n = p.readUInt16LE(o); o += 2; } else if (n === 0xfd) { n = p.readUIntLE(o, 3); o += 3; } else if (n === 0xfe) { n = Number(p.readBigUInt64LE(o)); o += 8; }
  return [p.toString('utf8', o, o + n), o + n];
}
const c = new My();
await c.connect('127.0.0.1', 19030);
const rows = sql => c.query(sql);

// The disk (bench/fair-disk.mjs contract). W by kind: the folders of a BE storage root as be/src/storage/olap_define.h at
// 4.1.5-release names them (https://github.com/apache/doris/blob/4.1.5-release/be/src/storage/olap_define.h); meta/ =
// the tablet meta (RocksDB), wal/ = group commit WAL (not used by Stream Load here); fe/ = the FE catalog and edit log.
const MOUNTS = [['/opt/apache-doris/be/storage', 'be'], ['/opt/apache-doris/fe/doris-meta', 'fe'], ['/opt/apache-doris/be/log', 'be-log'],
  ['/opt/apache-doris/fe/log', 'fe-log']].map(([c, h]) => [c, path.join(store, h)]);
const RULES = [
  [/^(be-log|fe-log)\//, 'logs'],
  [/^be\/error_log\//, 'logs'],
  [/^be\/(trash|unused|spill_gc)\//, 'trash'],
  [/^be\/(tmp|spill|clone|mini_download|dpp_download|pending_delta|incremental_delta)\//, 'temp'],
  [/^be\/wal\//, 'wal'],
  [/^be\/data\//, 'data'],
  [/^be\/(meta\/|cluster_id$|deploy_mode$)/, 'metadata'],
  [/^fe\//, 'metadata'],
];
// The tablets of the table as the BE reports them (information_schema.backend_tablets).
const tabletStats = async ids => {
  const st = await rows(`select TABLET_ID, TABLET_LOCAL_SIZE, VERSION_COUNT from information_schema.backend_tablets where TABLET_ID in (${ids.join(',')})`);
  if (st.length !== ids.length) throw new Error(`backend_tablets has ${st.length} of ${ids.length} tablets`);
  return st;
};
const tabletIdsOf = async () => (await rows('show tablets from bench.spans')).map(t => t.TabletId);
// L = sum of TABLET_LOCAL_SIZE of the table's tablets: the BE sums total_disk_size (data + inverted index) of each current
// rowset (be/src/information_schema/schema_tablets_scanner.cpp at 4.1.5-release). An API figure (exact: false): the
// files of those rowsets were not listed and statted.
// L is read from the running server after the load; W and A are measured at rest by `rest` (run.sh stops the container).
const boundary = () => `the root holds the BE storage root (be/), the FE meta dir (fe/), and the BE and FE log folders (be-log/, fe-log/; ${['fe-log', 'be-log'].map(d => `${d}/ ${fs.readdirSync(path.join(store, d)).length} entries`).join(', ')} when this was written: an empty one means the image wrote its logs elsewhere and W misses them). ` +
  'Outside the root: the console stream of the FE (docker logs), the FE temp_dir and conf edits of the entrypoint (the image layer).';
const loadPlan = async () => {
  const st = await tabletStats(await tabletIdsOf());
  return restPlan({
    roots: [store], rules: RULES, linkMap: MOUNTS,
    published: {
      bytes: st.reduce((a, t) => a + Number(t.TABLET_LOCAL_SIZE), 0), exact: false,
      method: 'sum of TABLET_LOCAL_SIZE of the tablets of bench.spans from information_schema.backend_tablets: the BE sums total_disk_size (data + inverted index) of each current rowset (schema_tablets_scanner.cpp at 4.1.5-release; https://doris.apache.org/docs/4.x/admin-manual/system-tables/information_schema/backend_tablets/)',
      cross_check: { tablets: st.length, max_version_count: Math.max(...st.map(t => Number(t.VERSION_COUNT))) },
    },
    boundary: boundary(),
  });
};

if (mode === 'ingest') {
  await rows('create database if not exists bench');
  await rows('use bench');
  await rows('drop table if exists spans force');
  const t0 = process.hrtime.bigint();
  const idx = (col, extra = '') => `INDEX idx_${col} (${col}) USING INVERTED ${extra}`;
  // english parser = split on spaces and punctuation; lower_case=true (default since 2.0.7, set so the DDL says it); stopwords=none: the
  // default list drops words like "a", "is", "the", and a whole-word search must find every word; no stemming in this parser;
  // support_phrase=true keeps positions for MATCH_PHRASE (https://doris.apache.org/docs/4.x/table-design/index/inverted-index/overview/;
  // checked in the 4.1.5-release source: be/src/storage/index/inverted/analyzer/analyzer.cpp, InvertedIndexUtil.java accepts only "none").
  const text = 'PROPERTIES("parser" = "english", "lower_case" = "true", "stopwords" = "none", "support_phrase" = "true")';
  await rows(`create table spans (
    traceId varchar(64) not null, startedAt bigint not null, spanId varchar(64) not null, userId varchar(64), parentSpanId varchar(64),
    name varchar(256), spanType varchar(32) not null, model varchar(128), endedAt bigint, inputTokens bigint, outputTokens bigint,
    error string, input string not null, output string not null,
    ${idx('input', text)}, ${idx('output', text)}, ${idx('spanType')}, ${idx('model')}, ${idx('userId')}, ${idx('error')}
  ) duplicate key (traceId, startedAt) distributed by hash (traceId) buckets 4
  properties ("replication_num" = "1")`);
  // Stream Load: JSON lines, chunks of ~32 MB cut on line ends, one HTTP PUT per chunk, straight to the BE (no FE redirect).
  const CHUNK = 32 << 20; // 128 MB chunks hit MEM_LIMIT_EXCEEDED on heavy data (BE limit 1.95 GB)
  let n = 0, chunk = 0, retries = 0;
  const load = async (body, lines, tries = 0) => {
    const r = await fetch('http://127.0.0.1:18040/api/bench/spans/_stream_load', {
      method: 'PUT', body, headers: { ...BE_AUTH,
        format: 'json', read_json_by_line: 'true', label: `${profile}_${Date.now()}_${chunk++}`, 'Content-Type': 'text/plain' },
    });
    const j = await r.json();
    // A failed load is rolled back (new label on retry), so a retry cannot double-load. ponytail: fixed 5 s wait, 20 tries.
    if (j.Status === 'Fail' && /MEM_LIMIT_EXCEEDED/.test(j.Message) && tries < 20) { retries++; await new Promise(r => setTimeout(r, 5000)); return load(body, lines, tries + 1); }
    if (j.Status !== 'Success' || j.NumberLoadedRows !== lines || j.NumberFilteredRows) throw new Error('stream load: ' + JSON.stringify(j).slice(0, 600));
    n += j.NumberLoadedRows;
  };
  const fh = fs.createReadStream(path.join(dataDir, 'spans.ndjson'), { highWaterMark: 8 << 20 });
  let parts = [], size = 0, lines = 0, tail = Buffer.alloc(0);
  const countNl = b => { let k = 0, i = -1; while ((i = b.indexOf(10, i + 1)) >= 0) k++; return k; };
  for await (const d of fh) {
    const cut = d.lastIndexOf(10);
    if (cut < 0) { tail = Buffer.concat([tail, d]); continue; }
    const head = Buffer.concat([tail, d.subarray(0, cut + 1)]); tail = d.subarray(cut + 1);
    parts.push(head); size += head.length; lines += countNl(head);
    if (size >= CHUNK) { await load(Buffer.concat(parts), lines); parts = []; size = 0; lines = 0; }
  }
  if (tail.length) { parts.push(Buffer.concat([tail, Buffer.from('\n')])); lines++; }
  if (parts.length) await load(Buffer.concat(parts), lines);
  // Wait for compaction: ask the BE to fully compact every tablet, then poll until no full compaction runs on any tablet
  // (GET /api/compaction/run_status) and each tablet is down to a few rowsets (VERSION_COUNT from the BE itself, via
  // information_schema.backend_tablets). https://doris.apache.org/docs/4.x/admin-manual/open-api/be-http/compaction-run
  // A timeout fails the run: the size and time of an unfinished compaction are not a result.
  const tabletIds = await tabletIdsOf();
  const triggerFailed = [];
  for (const id of tabletIds) {
    const j = await (await fetch(`${BE}/api/compaction/run?tablet_id=${id}&compact_type=full`, { method: 'POST', headers: BE_AUTH })).json().catch(e => ({ status: String(e) }));
    if (j.status !== 'Success') triggerFailed.push(`${id}: ${errorNote(JSON.stringify(j), 'COMPACTION_TRIGGER')}`); // e.g. a compaction already runs; the wait below decides. The BE text goes to stderr only.
  }
  for (let i = 0; ; i++) {
    const running = [];
    for (const id of tabletIds) {
      const j = await (await fetch(`${BE}/api/compaction/run_status?tablet_id=${id}`, { headers: BE_AUTH })).json();
      if (j.status !== 'Success') throw new Error(`compaction run_status ${id}: ${JSON.stringify(j).slice(0, 300)}`);
      if (j.run_status) running.push(id);
    }
    const st = await tabletStats(tabletIds);
    const maxVersions = Math.max(...st.map(t => Number(t.VERSION_COUNT)));
    if (!running.length && maxVersions <= 2) break;
    if (i >= 1800) throw new Error(`compaction not finished after 1800 s: running=${running} max VERSION_COUNT=${maxVersions} trigger failures=${triggerFailed}`);
    await sleep(1000);
  }
  const [{ k }] = await rows('select count(*) k from bench.spans');
  const seconds = ms(t0) / 1000;
  if (Number(k) !== truth.spans || n !== truth.spans) throw new Error(`loaded ${n}, table has ${k}, truth says ${truth.spans}`);
  // L after the readiness barrier (load, full compaction done); W and A at rest, by `rest`.
  const rest = await loadPlan();
  // disk = the old disk_bytes, as before: du of the BE storage dir (allocated blocks; FE metadata not counted).
  const disk = du(path.join(store, 'be'));
  fs.writeFileSync(stateFile, JSON.stringify({ seconds, disk, retries, triggerFailed, rest, load_pid: process.pid }));
  console.log(JSON.stringify({ engine: 'doris', variant, profile, ingest_seconds: +seconds.toFixed(2), published_GB: +(rest.published.bytes / 1e9).toFixed(3) }));
  c.s.destroy();
  process.exit(0);
}

await rows('use bench');
// Answer and intermediate-result caches off for this session (each one checked in SessionVariable.java at 4.1.5-release):
// - enable_sql_cache (default true in 4.1: the FE returns a saved result for a repeated SQL text): https://doris.apache.org/docs/4.x/query-acceleration/sql-cache-manual/
// - enable_query_cache (pipeline aggregation result cache; default false, set so the file says it): https://doris.apache.org/docs/4.x/query-acceleration/query-cache/
// - enable_condition_cache (default true: saves which row ranges matched a filter): https://doris.apache.org/docs/4.x/query-acceleration/condition-cache/
// - enable_inverted_index_query_cache (default true: "cache the results of inverted index queries", the match bitmaps).
// The partition cache has no switch in 4.1.5: it was removed (fe CacheAnalyzer.java: "already remove the entrance of partition cache").
// Kept on: enable_inverted_index_query (the index itself), page cache, segment cache, inverted index searcher cache (open readers, not answers).
// Read back with SHOW VARIABLES in this connection before the first timed query (bench/fair.mjs checkSettings: a mismatch
// stops the run). Doris prints a boolean variable as true/false (VariableMgr.getValue, fe-core at 4.1.5-release).
const CACHE_OFF = { enable_sql_cache: 'false', enable_query_cache: 'false', enable_condition_cache: 'false', enable_inverted_index_query_cache: 'false' };
for (const v of Object.keys(CACHE_OFF)) await rows(`set ${v} = false`);
const cacheState = {};
for (const v of Object.keys(CACHE_OFF)) cacheState[v] = (await rows(`show variables like '${v}'`))[0]?.Value ?? null; // one connection: one query at a time
const caches_checked = checkSettings(CACHE_OFF, cacheState, 'doris session variables');
const same = (a, b) => JSON.stringify(a) === JSON.stringify(b);
const word = (w, f = 'MATCH_ANY') => `(input ${f} ${q(w)} or output ${f} ${q(w)})`;
// Each query builds its answer inside the timed part and returns its check (bench/fair.mjs runQueries).
const Q = {
  Q1: async () => {
    const [r] = await rows(`select count(*) n from spans where ${word(RARE)}`);
    const n = Number(r.n);
    return () => [n === truth.q1_rare_spans, `count=${n}`];
  },
  Q2: async () => {
    const ids = (await rows(`select spanId from spans where ${word(COMMON)} order by startedAt desc, spanId limit 50`)).map(x => x.spanId);
    return () => [same(ids, truth.q2_newest50), `rows=${ids.length}`];
  },
  Q3: async () => {
    const [r] = await rows(`select count(*) n from spans where ${word(PHRASE, 'MATCH_PHRASE')}`);
    const n = Number(r.n);
    return () => [n === truth.q3_phrase_spans, `count=${n}`];
  },
  Q4: async () => {
    const times = [], got = [];
    let bytes = 0;
    for (const t of truth.q4_traces) {
      const t0 = process.hrtime.bigint();
      const r = await rows(`select * from spans where traceId = ${q(t.traceId)}`);
      for (const x of r) bytes += x.input.length + x.output.length;
      times.push(ms(t0));
      got.push([r, t]);
    }
    times.sort((a, b) => a - b);
    return { ms: times[times.length >> 1], check: () => {
      let ok = true, why = '';
      for (const [r, t] of got) { // outside the timed part: all 14 fields (the MySQL text protocol gives numbers as strings, NULL as null)
        const [good, w] = checkQ4Trace(r, t);
        if (!good && ok) why = w;
        ok &&= good;
      }
      return [ok, `payload_chars=${bytes}${why && ' ' + why}`];
    } };
  },
  Q5: async () => {
    const ids = (await rows(`select traceId from spans where spanType = 'agent_run' and userId = ${q(Q5_USER)} order by startedAt desc, traceId limit 50`)).map(x => x.traceId);
    return () => [same(ids, truth.q5_newest50), `rows=${ids.length}`];
  },
  Q6: async () => {
    const r = await rows(`select model, sum(inputTokens + outputTokens) n from spans where spanType = 'model_generation' and startedAt >= ${AGG_FROM} group by model`);
    const got = Object.fromEntries(r.map(x => [x.model, Number(x.n)]));
    return () => [sameSums(got, r.length, truth.q6_tokens_by_model), `groups=${r.length}`];
  },
  Q7: async () => {
    const m = `from spans r where r.spanType = 'agent_run'
      and r.traceId in (select traceId from spans where spanType = 'tool_call' and error is not null)
      and r.traceId in (select traceId from spans where spanType = 'model_generation' and model = ${q(Q7_MODEL)})`;
    const [n] = await rows(`select count(*) n ${m}`);
    const count = Number(n.n);
    const ids = (await rows(`select r.traceId ${m} order by r.startedAt desc, r.traceId limit 50`)).map(x => x.traceId);
    return () => [count === truth.q7_traces && same(ids, truth.q7_newest50), `count=${count}`];
  },
  Q8: async () => {
    const [r] = await rows(`select count(*) n from spans where ${word(COMMON)} and spanType = 'tool_call' and startedAt >= ${AGG_FROM}`);
    const n = Number(r.n);
    return () => [n === truth.q8_spans, `count=${n}`];
  },
};

const queries = await runQueries(Q);
const afterQueries = snapshot({ phase: 'after-queries', roots: [store], rules: RULES, linkMap: MOUNTS, published: { bytes: null, reason: 'not measured after the queries' }, boundary: boundary() });
const ing = JSON.parse(fs.readFileSync(stateFile, 'utf8'));
const [{ Version }] = await rows('show backends');
// Persistence policy, read at run time. BE: sync_file_on_close (fsync of segment/index files when a writer closes) and sync_tablet_meta
// (fsync of tablet meta), be/src/common/config.cpp at 4.1.5-release (https://raw.githubusercontent.com/apache/doris/4.1.5-release/be/src/common/config.cpp).
// FE: master_sync_policy (the FE edit log, BDB JE), fe-common Config.java at 4.1.5-release.
let beConf = {}, feSync = null;
try {
  const all = await (await fetch(`${BE}/api/show_config`, { headers: BE_AUTH })).json(); // [[name, type, value, mutable], ...]
  for (const [k, , v] of all) if (k === 'sync_file_on_close' || k === 'sync_tablet_meta') beConf[k] = v;
} catch (e) { beConf = { error: errorNote(e, 'CONFIG_ERROR') }; }
try { feSync = (await rows(`admin show frontend config like 'master_sync_policy'`))[0]?.Value ?? null; } catch (e) { feSync = errorNote(e, 'CONFIG_ERROR'); }
const synced = beConf.sync_file_on_close === 'true' && beConf.sync_tablet_meta === 'true' && feSync === 'SYNC';
fs.writeFileSync(resultFile, JSON.stringify({
  engine: 'doris', variant, profile, version: Version,
  settings: `Docker ${process.env.IMAGE} (all-in-one: 1 FE + 1 BE in one container), new container per run in the server lane of bench/lane.sh (SERVER_MEM=${process.env.SERVER_MEM}, SERVER_CPUS=${process.env.SERVER_CPUS}, swap off; ` +
    `the limits Docker applied and the image digest are in runtime.container), FE_HEAP=${process.env.FE_HEAP} (1/4 of the lane memory) and BE mem_limit=65% (image default 40% made Stream Load fail with MEM_LIMIT_EXCEEDED at 3g; leaves ~10% for OS/page cache), ` +
    'BE storage, FE meta and both log folders bind-mounted from a fresh run root bench/doris/.data/run-XXXXXXXX/store (bench/lane.sh) ' + dockerMountWord() + '. ' + (process.platform === 'darwin' ? 'vm.max_map_count is already 262144 in the VM' : `vm.max_map_count is ${fs.readFileSync('/proc/sys/vm/max_map_count', 'utf8').trim()} on this host (bench/ec2/fair-user-data.sh sets 2000000)`) + ' and the image sets SKIP_CHECK_ULIMIT, so no other host workaround was needed. ' +
    'Image defaults that matter: force_olap_table_replication_num=1, disable_balance=true. ' +
    'Table: DUPLICATE KEY (traceId, startedAt), HASH(traceId) 4 buckets, replication_num=1 (one BE). Key = traceId first so Q4 (all spans of a trace) is a prefix-index lookup that also prunes to one bucket; ' +
    'startedAt second keeps a trace time-ordered. Q2/Q5 sort by startedAt but are driven by inverted indexes, so a time-first key was not needed. Key columns are varchar(64) because Doris cuts string keys at 36 bytes of prefix index; input/output are STRING (up to 2 GB). ' +
    'Inverted indexes (default storage format of 4.1.5, V3): input and output with parser=english (split on spaces and punctuation, no stemming), lower_case=true, stopwords=none (the default list would drop words like "a", "is", "the"), support_phrase=true ' +
    '(https://doris.apache.org/docs/4.x/table-design/index/inverted-index/overview/); spanType, model, userId, error unparsed. ' +
    'Word = (input MATCH_ANY w OR output MATCH_ANY w); phrase = MATCH_PHRASE on input OR output, no slop = adjacent and in order (a phrase across the input/output boundary would not match; the data has none). ' +
    `Load: Stream Load (format=json, read_json_by_line=true), ~32 MB chunks PUT (128 MB failed on heavy with MEM_LIMIT_EXCEEDED); a chunk that fails with MEM_LIMIT_EXCEEDED is retried after 5 s, up to 20 times (${ing.retries ?? 0} retries in this run, wait time is inside ingest_seconds) to the BE HTTP port directly, one label each; indexes are built at load. ` +
    `Ingest time includes a full compaction of every tablet (POST /api/compaction/run compact_type=full, then wait until /api/compaction/run_status says not running for every tablet AND VERSION_COUNT <= 2; a wait over 1800 s fails the run; trigger answers that were not Success: ${ing.triggerFailed?.length ? ing.triggerFailed.join('; ') : 'none'}). ` +
    `Session caches (read back after SET): ${JSON.stringify(cacheState)}. SQL goes over the MySQL protocol (port 9030) from a small client in run.mjs. Queries run after a container restart (new FE and BE processes); cold_ms: OS file cache may be warm.`,
  ingest_seconds: ing.seconds, ingest_spans_per_sec: Math.round(truth.spans / ing.seconds), raw_bytes: truth.bytes,
  ...fairFields({
    durability: synced ? 'disk-synced' : 'OS-buffered',
    durability_note: `Read at run time: BE sync_file_on_close=${beConf.sync_file_on_close ?? beConf.error}, sync_tablet_meta=${beConf.sync_tablet_meta ?? beConf.error}; FE master_sync_policy=${feSync}. ` +
      'A Stream Load answers Success after the load transaction is committed and published. With the 4.1.5 defaults a file writer fsyncs on close (sync_file_on_close=true, "sync when closing a file writer"; that the load path asks for it was not traced), but the tablet meta is not fsynced (sync_tablet_meta=false, "sync tablet_meta when modifying meta"). ' +
      'Our reading (not tested): the acknowledged load then depends on OS buffers until the meta is synced, so the tier here is OS-buffered unless all three settings sync. ' +
      'Sources: be/src/common/config.cpp and fe-common Config.java at 4.1.5-release (https://raw.githubusercontent.com/apache/doris/4.1.5-release/be/src/common/config.cpp). No doc was found that says when a Stream Load is fsynced. ' +
      '' + dockerSyncNote() + '.',
    caches_off: 'Session variables set to false and read back: enable_sql_cache (https://doris.apache.org/docs/4.x/query-acceleration/sql-cache-manual/), enable_query_cache (https://doris.apache.org/docs/4.x/query-acceleration/query-cache/), ' +
      'enable_condition_cache (https://doris.apache.org/docs/4.x/query-acceleration/condition-cache/), enable_inverted_index_query_cache (match bitmaps; SessionVariable.java at 4.1.5-release). ' +
      'Partition cache: removed in 4.1.5, nothing to turn off. Kept on: enable_inverted_index_query (the index itself), page cache, segment cache, inverted index searcher cache (open index readers). ' +
      'Known gap, not verified (bench/FAIR-RUN.md limits): the BE reads the NULL bitmap of an inverted index through the same query cache without checking the session switch (inverted_index_reader.cpp read_null_bitmap at 4.1.5-release); that can matter for "error is not null" in Q7.',
    caches_checked,
    disk: diskFields([ing.snap, afterQueries], { bytes: ing.disk,
      note: 'du -sk of the BE storage dir after the full compaction: allocated blocks on ' + hostWord() + ' of tablet files, tablet meta, old rowsets not yet removed and trash; no FE metadata, no logs' }),
  }),
  ...runtimeFields({ laneFile: process.env.LANE_FILE || lane }),
  queries,
}, null, 1));
c.s.destroy();
exitOnWrong(queries);
