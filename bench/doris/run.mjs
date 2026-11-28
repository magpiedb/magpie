// Apache Doris (all-in-one image: 1 FE + 1 BE). DUPLICATE KEY table, inverted indexes (english parser, phrase support).
// Load = Stream Load (HTTP PUT, json lines) straight to the BE. SQL = tiny MySQL-protocol client below (no npm deps).
// usage: node bench/doris/run.mjs ingest|query <profile> [variant=inverted]   (server started by run.sh)
import fs from 'node:fs';
import net from 'node:net';
import path from 'node:path';
import { execSync } from 'node:child_process';

const [mode, profile = 'dev', variant = 'inverted'] = process.argv.slice(2);
if (variant !== 'inverted') throw new Error(`unknown variant ${variant}`);
const root = path.resolve(import.meta.dirname, '../..');
const dataDir = path.join(root, 'data', profile);
const stateFile = path.join(import.meta.dirname, '.data', `${profile}-${variant}.ingest.json`);
const resultFile = path.join(root, 'results', `doris-${variant}-${profile}.json`);
const truth = JSON.parse(fs.readFileSync(path.join(dataDir, 'truth.json'), 'utf8'));
const { RARE, COMMON, PHRASE } = truth.needles;
const { AGG_FROM, Q5_USER, Q7_MODEL } = truth.params;
const ms = t0 => Number(process.hrtime.bigint() - t0) / 1e6;
const q = s => `'${String(s).replace(/\\/g, '\\\\').replace(/'/g, "\\'")}'`;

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

if (mode === 'ingest') {
  await rows('create database if not exists bench');
  await rows('use bench');
  await rows('drop table if exists spans force');
  const t0 = process.hrtime.bigint();
  const idx = (col, extra = '') => `INDEX idx_${col} (${col}) USING INVERTED ${extra}`;
  const text = 'PROPERTIES("parser" = "english", "support_phrase" = "true")';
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
      method: 'PUT', body, headers: { Authorization: 'Basic ' + Buffer.from('root:').toString('base64'),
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
  // Wait for compaction: ask the BE to fully compact every tablet, then poll until each tablet is down to a few rowsets.
  const tablets = await rows('show tablets from bench.spans');
  for (const t of tablets) await fetch(`http://127.0.0.1:18040/api/compaction/run?tablet_id=${t.TabletId}&compact_type=full`, { method: 'POST' }).catch(() => {});
  for (let i = 0; i < 600; i++) {
    const v = (await rows('show tablets from bench.spans')).map(t => Number(t.VersionCount));
    if (Math.max(...v) <= 2) break;
    await new Promise(r => setTimeout(r, 1000));
  }
  const [{ k }] = await rows('select count(*) k from bench.spans');
  const seconds = ms(t0) / 1000;
  if (Number(k) !== truth.spans || n !== truth.spans) throw new Error(`loaded ${n}, table has ${k}, truth says ${truth.spans}`);
  // disk = real size of the BE storage dir (segments + inverted index files), FE metadata excluded.
  const disk = Number(execSync(`du -sk ${JSON.stringify(path.join(import.meta.dirname, '.data/be'))}`).toString().split('\t')[0]) * 1024;
  fs.mkdirSync(path.dirname(stateFile), { recursive: true });
  fs.writeFileSync(stateFile, JSON.stringify({ seconds, disk, retries }));
  console.log(JSON.stringify({ engine: 'doris', variant, profile, ingest_seconds: +seconds.toFixed(2), disk_GB: +(disk / 1e9).toFixed(3) }));
  c.s.destroy();
  process.exit(0);
}

await rows('use bench');
await rows('set enable_sql_cache = false'); // Doris 4.1 default is true: the FE returns a saved result for a repeated SQL text, so warm runs would not run the query
const same = (a, b) => JSON.stringify(a) === JSON.stringify(b);
const word = (w, f = 'MATCH_ANY') => `(input ${f} ${q(w)} or output ${f} ${q(w)})`;
const Q = {
  Q1: async () => {
    const [r] = await rows(`select count(*) n from spans where ${word(RARE)}`);
    return [Number(r.n) === truth.q1_rare_spans, `count=${r.n}`];
  },
  Q2: async () => {
    const r = await rows(`select spanId from spans where ${word(COMMON)} order by startedAt desc, spanId limit 50`);
    return [same(r.map(x => x.spanId), truth.q2_newest50), `rows=${r.length}`];
  },
  Q3: async () => {
    const [r] = await rows(`select count(*) n from spans where ${word(PHRASE, 'MATCH_PHRASE')}`);
    return [Number(r.n) === truth.q3_phrase_spans, `count=${r.n}`];
  },
  Q4: async () => {
    const times = [];
    let ok = true, bytes = 0;
    for (const t of truth.q4_traces) {
      const t0 = process.hrtime.bigint();
      const r = await rows(`select * from spans where traceId = ${q(t.traceId)}`);
      for (const x of r) bytes += x.input.length + x.output.length;
      times.push(ms(t0));
      ok &&= r.length === t.spans;
    }
    times.sort((a, b) => a - b);
    return [ok, `payload_chars=${bytes}`, times[times.length >> 1]];
  },
  Q5: async () => {
    const r = await rows(`select traceId from spans where spanType = 'agent_run' and userId = ${q(Q5_USER)} order by startedAt desc, traceId limit 50`);
    return [same(r.map(x => x.traceId), truth.q5_newest50), `rows=${r.length}`];
  },
  Q6: async () => {
    const r = await rows(`select model, sum(inputTokens + outputTokens) n from spans where spanType = 'model_generation' and startedAt >= ${AGG_FROM} group by model`);
    const got = Object.fromEntries(r.map(x => [x.model, Number(x.n)]));
    return [Object.entries(truth.q6_tokens_by_model).every(([k, v]) => got[k] === v) && r.length === Object.keys(truth.q6_tokens_by_model).length, `groups=${r.length}`];
  },
  Q7: async () => {
    const m = `from spans r where r.spanType = 'agent_run'
      and r.traceId in (select traceId from spans where spanType = 'tool_call' and error is not null)
      and r.traceId in (select traceId from spans where spanType = 'model_generation' and model = ${q(Q7_MODEL)})`;
    const [n] = await rows(`select count(*) n ${m}`);
    const r = await rows(`select r.traceId ${m} order by r.startedAt desc, r.traceId limit 50`);
    return [Number(n.n) === truth.q7_traces && same(r.map(x => x.traceId), truth.q7_newest50), `count=${n.n}`];
  },
  Q8: async () => {
    const [r] = await rows(`select count(*) n from spans where ${word(COMMON)} and spanType = 'tool_call' and startedAt >= ${AGG_FROM}`);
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
    ok &&= res[0];
    note = res[1];
  }
  queries[id] = { ok, cold_ms: +runs[0].toFixed(3), warm_ms: runs.slice(1).map(x => +x.toFixed(3)), note };
  const warm = [...queries[id].warm_ms].sort((a, b) => a - b)[3];
  console.log(id, ok ? 'ok ' : 'FAIL', `cold=${queries[id].cold_ms}ms warm_p50=${warm}ms`, note);
}
const ing = JSON.parse(fs.readFileSync(stateFile, 'utf8'));
const [{ Version }] = await rows('show backends');
fs.writeFileSync(resultFile, JSON.stringify({
  engine: 'doris', variant, profile, version: Version,
  settings: `Docker ${process.env.IMAGE} (all-in-one: 1 FE + 1 BE in one container), --memory ${process.env.MEM}, FE_HEAP=${process.env.FE_HEAP} (1/4 of container) and BE mem_limit=65% (image default 40% made Stream Load fail with MEM_LIMIT_EXCEEDED at 3g; leaves ~10% for OS/page cache), ` +
    'data bind-mounted from bench/doris/.data (Docker Desktop virtiofs). vm.max_map_count is already 262144 in the VM and the image sets SKIP_CHECK_ULIMIT, so no host workaround was needed. ' +
    'Image defaults that matter: force_olap_table_replication_num=1, disable_balance=true. ' +
    'Table: DUPLICATE KEY (traceId, startedAt), HASH(traceId) 4 buckets, replication_num=1 (one BE). Key = traceId first so Q4 (all spans of a trace) is a prefix-index lookup that also prunes to one bucket; ' +
    'startedAt second keeps a trace time-ordered. Q2/Q5 sort by startedAt but are driven by inverted indexes, so a time-first key was not needed. Key columns are varchar(64) because Doris cuts string keys at 36 bytes of prefix index; input/output are STRING (up to 2 GB). ' +
    'Inverted indexes: input and output with parser=english (lowercase, no stemming) and support_phrase=true; spanType, model, userId, error unparsed. ' +
    'Word = (input MATCH_ANY w OR output MATCH_ANY w); phrase = MATCH_PHRASE on input OR output (a phrase across the input/output boundary would not match; the data has none). ' +
    `Load: Stream Load (format=json, read_json_by_line=true), ~32 MB chunks PUT (128 MB failed on heavy with MEM_LIMIT_EXCEEDED); a chunk that fails with MEM_LIMIT_EXCEEDED is retried after 5 s, up to 20 times (${ing.retries ?? 0} retries in this run, wait time is inside ingest_seconds) to the BE HTTP port directly, one label each; indexes are built at load. ` +
    'Ingest time includes a full compaction of every tablet (POST /api/compaction/run, wait until VersionCount <= 2). disk_bytes = du of the BE storage dir (FE metadata not counted). ' +
    'Session: enable_sql_cache=false (default true in 4.1 returns saved results for a repeated query; other engines have no result cache on). Kept on (defaults): page cache, inverted index searcher and query cache, condition cache (like the Elasticsearch filter cache). SQL goes over the MySQL protocol (port 9030) from a small client in run.mjs. Queries run after a container restart (new FE and BE processes); cold_ms: OS file cache may be warm.',
  ingest_seconds: ing.seconds, ingest_spans_per_sec: Math.round(truth.spans / ing.seconds), disk_bytes: ing.disk, raw_bytes: truth.bytes, queries,
}, null, 1));
c.s.destroy();
