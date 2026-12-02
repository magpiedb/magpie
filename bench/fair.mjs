// Shared rules of the fair re-run (ANU-70) for the JavaScript harnesses of other engines.
// The Rust harnesses (bench/tantivy, bench/tantivy-deep) and bench/chdb copy these rules; keep them the same.
import fs from 'node:fs';
import path from 'node:path';
import { spawnSync } from 'node:child_process';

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

// Exit status of a harness: 1 when an answer is wrong. A query marked "not supported" in its note is a finding, not a
// wrong answer (SPEC Rules; bench/report.mjs prints n/a for it), so it does not set 1. Call after the result file is written.
export const exitOnWrong = queries => {
  const wrong = Object.entries(queries).filter(([, q]) => !q.ok && !/not supported/i.test(q.note ?? ''));
  for (const [id, q] of wrong) console.error(`WRONG ${id}: ${q.note ?? ''}`);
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
//   disk_live_bytes:  the live data (text, columns, every index) after the load.
//   disk_store_bytes: the whole store needed to recover it (plus WAL, catalog, metadata, kept versions).
//   disk_note:   what each of the two numbers counts.
// null = not measured. Never invent a value.
export const fairFields = ({ durability, durability_note, caches_off, disk_live_bytes = null, disk_store_bytes = null, disk_note }) => {
  if (!['RAM', 'OS-buffered', 'disk-synced'].includes(durability)) throw new Error(`durability must be RAM, OS-buffered or disk-synced, not ${durability}`);
  return { durability, durability_note, caches_off, disk_live_bytes, disk_store_bytes, disk_note };
};

// Bytes of every file under a path (file lengths, not allocated blocks), for the disk numbers.
export const pathBytes = p => {
  if (!fs.existsSync(p)) return 0;
  const st = fs.lstatSync(p); // a symlink counts 0: ClickHouse/chDB link data/<db> to store/<uuid>
  if (st.isSymbolicLink()) return 0;
  if (!st.isDirectory()) return st.size;
  return fs.readdirSync(p).reduce((n, f) => n + pathBytes(path.join(p, f)), 0);
};
