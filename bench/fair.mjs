// Shared rules of the fair re-run (ANU-70) for the JavaScript harnesses of other engines.
// The Rust harnesses (bench/tantivy, bench/tantivy-deep) and bench/chdb copy these rules; keep them the same.
import fs from 'node:fs';
import path from 'node:path';
import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { DISK_CONTRACT } from './fair-disk.mjs';

const ROOT = path.resolve(import.meta.dirname, '..');

// RESULTS=<absolute dir> writes the result file there, not into results/ (bench/run-fair.sh uses results/fair).
export const resultFile = name => {
  const dir = process.env.RESULTS ?? path.join(ROOT, 'results');
  fs.mkdirSync(dir, { recursive: true });
  return path.join(dir, name);
};

// Q4, strong check, value by value. bench/q4-ref.mjs writes data/<profile>/q4-ref.ndjson: the data lines of the
// traces in truth.q4_traces, checked against the truth's span counts and bytes. Every span a harness reads back must
// be one of its trace's lines, with all 14 fields EQUAL (strings ===, integers exactly, null as null), and no span
// twice or missing. A byte count alone is weaker: a changed letter keeps the length. Run it OUTSIDE the timed part.
// Call useQ4Ref(dataDir) once before the queries (it makes the file if it is missing).
export const FIELDS = ['traceId', 'userId', 'spanId', 'parentSpanId', 'name', 'spanType', 'model', 'startedAt', 'endedAt',
  'inputTokens', 'outputTokens', 'error', 'input', 'output'];
const NUM = new Set(['startedAt', 'endedAt', 'inputTokens', 'outputTokens']);
let q4Ref = null; // traceId -> { bytes, spans: Map(spanId -> the data's span) }
export const useQ4Ref = dataDir => {
  // An empty sample would let Q4 pass with nothing checked (a loop over no traces).
  const { q4_traces } = JSON.parse(fs.readFileSync(path.join(dataDir, 'truth.json'), 'utf8'));
  if (!Array.isArray(q4_traces) || q4_traces.length === 0) throw new Error(`${dataDir}/truth.json: q4_traces is empty, Q4 cannot be checked`);
  const f = path.join(dataDir, 'q4-ref.ndjson');
  if (!fs.existsSync(f)) {
    const r = spawnSync(process.execPath, [path.join(ROOT, 'bench/q4-ref.mjs'), path.basename(dataDir)], { stdio: 'inherit' });
    if (r.status !== 0) throw new Error(`bench/q4-ref.mjs ${path.basename(dataDir)} failed`);
  }
  q4Ref = new Map();
  for (const line of fs.readFileSync(f, 'utf8').split('\n')) {
    if (!line) continue;
    const o = JSON.parse(line);
    const t = q4Ref.get(o.traceId) ?? q4Ref.set(o.traceId, { bytes: 0, spans: new Map() }).get(o.traceId);
    t.bytes += Buffer.byteLength(line) + 1;
    t.spans.set(o.spanId, o);
  }
};
// An integer field read back, as a BigInt, or undefined when it is not an integer. Booleans, '', fractions, NaN and
// Infinity are refused BEFORE any conversion (Number(true) is 1 and Number('') is 0). A driver string of digits (pg
// bigint, ClickHouse Int64 as text) is parsed on purpose. Exact, as the Rust checkers (serde_json Value equality).
const INT_STR = /^-?(0|[1-9][0-9]*)$/;
const intOf = v => {
  if (typeof v === 'bigint') return v;
  if (typeof v === 'number') return Number.isSafeInteger(v) ? BigInt(v) : undefined;
  if (typeof v === 'string' && INT_STR.test(v)) return BigInt(v);
  return undefined;
};
const sameValue = (f, got, want) => {
  if (got === undefined || got === null || want === null) return (got ?? null) === want;
  if (NUM.has(f)) {
    const g = intOf(got);
    return g !== undefined && g === intOf(want);
  }
  return got === want; // strings: === is byte for byte
};

// rows: the spans one engine call returned for trace t (an entry of truth.q4_traces). Returns [ok, why].
export const checkQ4Trace = (rows, t) => {
  if (!q4Ref) throw new Error('call useQ4Ref(dataDir) before checkQ4Trace');
  const ref = q4Ref.get(t.traceId);
  if (!ref || ref.spans.size !== t.spans || ref.bytes !== t.bytes) return [false, `q4-ref.ndjson does not fit the truth for trace ${t.traceId}: delete it and run again`];
  if (rows.length !== t.spans) return [false, `trace ${t.traceId}: ${rows.length} spans, truth ${t.spans}`];
  const seen = new Set();
  for (const s of rows) {
    const want = ref.spans.get(s.spanId);
    if (!want || seen.has(s.spanId)) return [false, `trace ${t.traceId}: span ${s.spanId} is not in the trace or comes twice`];
    seen.add(s.spanId);
    for (const f of FIELDS) {
      const v = s[f];
      if (!sameValue(f, v, want[f])) return [false, `trace ${t.traceId} span ${s.spanId}: ${f} differs (${typeof v} of length ${String(v).length}, data: ${typeof want[f]} of length ${String(want[f]).length})`];
    }
  }
  return [true, ''];
};

// Q6: the sums per model equal the truth exactly, and the engine gave one row per model (no extra or double group).
export const sameSums = (got, rows, want) =>
  rows === Object.keys(want).length && Object.keys(got).length === rows && Object.entries(want).every(([k, v]) => got[k] === v);

export const QUERY_IDS = ['Q1', 'Q2', 'Q3', 'Q4', 'Q5', 'Q6', 'Q7', 'Q8'];
const msSince = t0 => Number(process.hrtime.bigint() - t0) / 1e6;

// The 8 runs of each query (bench/SPEC.md "Protocol"), the same for every JS harness. A query function builds the
// whole answer: the engine calls and the client joins, filters and sorts it needs. The clock stops when it returns.
// It returns its check, a function () => [ok, note] that compares the answer with the truth AFTER the clock stopped
// (as bench/magpie, bench/tantivy, bench/clickhouse, bench/quickwit). Q4 times each trace itself and returns
// { ms, check }: its median ms per trace, and the check of all its traces.
//   unsupported: { Q6: 'why' } for a query the harness declares on purpose that the engine cannot answer.
//   extra:       { Q7: { client_side: true, note: 'what the harness does' } } added to the record.
// Every id of QUERY_IDS gets a record; a missing query function is a FAIL.
export const runQueries = async (Q, { unsupported = {}, extra = {}, runs = 8, digits = 3 } = {}) => {
  const unknown = Object.keys(Q).filter(id => !QUERY_IDS.includes(id));
  if (unknown.length) throw new Error(`runQueries: unknown queries ${unknown}`);
  const round = x => +x.toFixed(digits);
  const queries = {};
  for (const id of QUERY_IDS) {
    if (unsupported[id]) {
      queries[id] = { ok: false, status: 'unsupported', cold_ms: null, warm_ms: [], note: `not supported: ${unsupported[id]}` };
      console.log(id, 'n/a ', queries[id].note);
      continue;
    }
    if (!Q[id]) {
      queries[id] = { ok: false, status: 'fail', cold_ms: null, warm_ms: [], note: 'missing: the harness has no such query' };
      console.log(id, 'FAIL', queries[id].note);
      continue;
    }
    const times = [];
    let ok = true, note = '';
    for (let i = 0; i < runs; i++) {
      const t0 = process.hrtime.bigint();
      let t = null, res;
      try {
        const out = await Q[id]();
        t = msSince(t0); // the clock stops here: what follows is the check
        if (typeof out === 'function') res = out();
        else { t = out.ms; res = out.check(); }
      } catch (e) {
        t ??= msSince(t0);
        res = [false, errorNote(e)];
      }
      times.push(t);
      if (!res[0] && ok) note = res[1]; // keep the first failure
      ok &&= res[0] === true;
      if (ok) note = res[1];
    }
    const { note: how, ...more } = extra[id] ?? {};
    queries[id] = { ok, status: ok ? 'ok' : 'fail', cold_ms: round(times[0]), warm_ms: times.slice(1).map(round), note: how ? `${note}; ${how}` : note, ...more };
    const warm = [...queries[id].warm_ms].sort((a, b) => a - b)[queries[id].warm_ms.length >> 1];
    console.log(id, ok ? 'ok  ' : 'FAIL', `cold=${queries[id].cold_ms}ms warm_p50=${warm}ms`, queries[id].note);
  }
  return queries;
};
// A message of an engine, a driver or a parser can quote the data (a JSON.parse error quotes its input): with a real
// data set that is private text. A result file holds only a fixed code, the sha256 and the length of the message; the
// text goes to stderr, the harness log, which bench/run-fair.sh keeps out of results/ for a real data set.
export const errorNote = (e, code = 'QUERY_ERROR') => {
  const msg = String(e?.message ?? e);
  const h = createHash('sha256').update(msg).digest('hex').slice(0, 16);
  console.error(`${code} sha256=${h}: ${msg}`);
  return `error ${code}: message sha256=${h}, ${Buffer.byteLength(msg)} bytes (the text is on stderr only)`;
};

// The status of a query record: 'ok', 'fail', or 'unsupported' (only when the harness declares on purpose that the engine
// cannot answer it: runQueries `unsupported`). Never read from the text of a note: an error message can say anything.
// finishQueries: for a harness with its own loop (bench/clickhouse, bench/quickwit): every id of QUERY_IDS gets a
// record (a missing one is a FAIL) and every record a status from its `ok`.
export const finishQueries = queries => {
  for (const id of QUERY_IDS) queries[id] ??= { ok: false, status: 'fail', cold_ms: null, warm_ms: [], note: 'missing: the harness has no such query' };
  for (const q of Object.values(queries)) q.status ??= q.ok === true ? 'ok' : 'fail';
  return queries;
};

// Exit status of a harness: 1 when an answer is wrong, a query failed or is missing. A query with status
// 'unsupported' is a finding, not a failure (SPEC Rules; bench/report.mjs prints n/a). Call after the result file is written.
export const exitOnWrong = queries => {
  const wrong = [...new Set([...QUERY_IDS, ...Object.keys(queries)])]
    .filter(id => !queries[id] || !(queries[id].ok === true || queries[id].status === 'unsupported'));
  for (const id of wrong) console.error(`WRONG ${id}: ${queries[id] ? queries[id].note ?? '' : 'missing'}`);
  if (wrong.length) process.exitCode = 1;
};

// "One rule for all engines" (docs/market/9-rival-settings.md): every result file says
//   durability:  the tier at acknowledgment of a write: 'RAM' (in process memory only), 'OS-buffered' (handed to the
//                OS, no fsync: survives a crash of the process, not of the machine), 'disk-synced' (fsync or
//                F_FULLFSYNC before the ack). On macOS a plain fsync() leaves the data in the drive's cache;
//                only F_FULLFSYNC empties it (what Magpie's Durability::Disk does): the note must say which call. `durability_note`: the settings and the doc link. In Docker the disk
//                is the disk of the Linux VM: say so.
//   caches_off:  the answer caches and intermediate-result caches turned off, each with how and the doc link.
//                Page, block and file caches stay on (warm runs).
//   caches_checked: what the query process read back before the queries (checkSettings below), or the text that says
//                why there is nothing to read back (the engine has no such cache).
//   disk:        bench/fair-disk.mjs diskFields: the three sizes (folder_file_bytes, folder_allocated_bytes,
//                published_file_bytes), the inventory, and disk_bytes only as the labelled legacy field.
// The old disk_live_bytes / disk_store_bytes / disk_note mixed allocated blocks, relation sizes and part of a folder:
// they are refused here (bench/FAIR-RUN.md "Disk"). null = not measured. Never invent a value.
export const fairFields = ({ durability, durability_note, caches_off, caches_checked, disk, ...rest }) => {
  if (!['RAM', 'OS-buffered', 'disk-synced'].includes(durability)) throw new Error(`durability must be RAM, OS-buffered or disk-synced, not ${durability}`);
  const old = Object.keys(rest).filter(k => ['disk_live_bytes', 'disk_store_bytes', 'disk_note'].includes(k));
  if (old.length) throw new Error(`fairFields: ${old} are gone; give disk (bench/fair-disk.mjs diskFields)`);
  if (Object.keys(rest).length) throw new Error(`fairFields: unknown keys ${Object.keys(rest)}`);
  if (disk?.disk_contract !== DISK_CONTRACT) throw new Error('fairFields: disk must come from diskFields (bench/fair-disk.mjs)');
  if (caches_checked == null) throw new Error('fairFields: caches_checked: the settings read back in the query process, or why there are none');
  return { durability, durability_note, caches_off, caches_checked, ...disk, ...runFields() };
};

// The run a result belongs to (review B4): bench/fair-manifest.mjs accepts a result file only when it carries the run
// id and the config hash of its own manifest (bench/run-fair.sh exports both). null outside a fair run.
export const runFields = () => ({ fair_run: { run_id: process.env.FAIR_RUN_ID ?? null, config_sha256: process.env.FAIR_CONFIG_SHA256 ?? null } });

// The answer and intermediate-result caches must be off IN THE QUERY SESSION: the harness reads the settings back and
// calls this before the first timed query. A value that is not the one asked for stops the harness (exit 1 through the
// throw): a warm time from a cache is not a result. Returns the values read, for caches_checked.
export const checkSettings = (want, got, what) => {
  const bad = Object.entries(want).filter(([k, v]) => got?.[k] == null || String(got[k]) !== String(v));
  if (bad.length) throw new Error(`${what}: cache setting not as required: ${bad.map(([k, v]) => `${k}=${got?.[k]} (want ${v})`).join(', ')}`);
  return Object.fromEntries(Object.keys(want).map(k => [k, got[k]]));
};

// The peak resident set of this process (getrusage ru_maxrss). For an engine in process it holds the engine; it counts
// mapped file pages too, so it is not the engine's own heap (docs/agents/lessons.md: ps RSS and ru_maxrss).
export const peakRssBytes = () => process.resourceUsage().maxRSS * 1024;

// What the run had: Node, the host, and for a server engine the container record of bench/lane.sh (image digest, memory
// and CPU limit as Docker reports them). For an engine in process: the peak RSS of the load and query processes.
export const runtimeFields = ({ ingest_peak_rss_bytes = null, laneFile = null } = {}) => {
  const lane = laneFile ? JSON.parse(fs.readFileSync(laneFile, 'utf8')) : null;
  return {
    runtime: {
      node: process.versions.node, host: `${process.platform} ${process.arch}`,
      ...(lane ? { container: lane } : {
        memory: { ingest_peak_rss_bytes, query_peak_rss_bytes: peakRssBytes(),
          method: 'getrusage ru_maxrss of the harness process, the engine runs in it; counts mapped file pages, not the engine heap; no memory cap is set (macOS has none per process)' },
      }),
    },
  };
};

// What a sync of a store in Docker reaches on the machine of the run, and the name of that machine's file system side,
// for the result notes: a note must say what is true where it ran (2026-12-05: the race also runs on Linux, on EC2).
export const dockerSyncNote = (platform = process.platform) => platform === 'darwin'
  ? 'The fsync runs in the Linux VM of Docker Desktop on a virtiofs bind mount of a macOS folder; whether the host then does a full flush (F_FULLFSYNC) was not checked'
  : 'Docker runs natively on this Linux host: the fsync of the container is the host kernel\'s, on a bind mount of a folder of the machine\'s local disk; Linux has no F_FULLFSYNC (fsync is its strongest sync call)';
export const hostWord = (platform = process.platform) => (platform === 'darwin' ? 'the macOS host' : 'the Linux host');
export const dockerMountWord = (platform = process.platform) => (platform === 'darwin' ? '(Docker Desktop virtiofs)' : '(native Docker on Linux: a folder of the local disk)');
export const dockerFilesNote = (platform = process.platform) => platform === 'darwin'
  ? 'In Docker the files are on a virtiofs bind mount of the Linux VM of Docker Desktop.'
  : 'Docker runs natively on this Linux host: the files are on a bind mount of a folder of the machine\'s local disk.';

// Bytes of every file under a path (file lengths, not allocated blocks): only for the legacy disk_bytes of a harness
// that counted this way before. A missing path gives 0 here: never use it for the fair sizes (bench/fair-disk.mjs).
// It walks a RUNNING server's folder: a file or folder the server deletes during the walk (a compaction, a flush) counts
// 0, never a crash (GreptimeDB's own walk stopped its step with ENOENT on dev, 2026-12-05).
const gone = e => e?.code === 'ENOENT';
export const pathBytes = p => {
  let st;
  try { st = fs.lstatSync(p); } catch (e) { if (gone(e)) return 0; throw e; }
  if (st.isSymbolicLink()) return 0; // a symlink counts 0: ClickHouse/chDB link data/<db> to store/<uuid>
  if (!st.isDirectory()) return st.size;
  let names;
  try { names = fs.readdirSync(p); } catch (e) { if (gone(e)) return 0; throw e; }
  return names.reduce((n, f) => n + pathBytes(path.join(p, f)), 0);
};
