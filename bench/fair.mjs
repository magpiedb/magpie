// Shared rules of the fair re-run (ANU-70) for the JavaScript harnesses of other engines.
// The Rust harnesses (bench/tantivy, bench/tantivy-deep) and bench/chdb copy these rules; keep them the same.
import fs from 'node:fs';
import path from 'node:path';

const ROOT = path.resolve(import.meta.dirname, '..');

// RESULTS=<absolute dir> writes the result file there, not into results/ (bench/run-fair.sh uses results/fair).
export const resultFile = name => {
  const dir = process.env.RESULTS ?? path.join(ROOT, 'results');
  fs.mkdirSync(dir, { recursive: true });
  return path.join(dir, name);
};

// Q4, strong check: truth.q4_traces[i].bytes is the sum of the ndjson line lengths of the trace's spans
// (bench/gen.mjs: JSON.stringify of the 14 fields + '\n', ASCII text; bench/real/convert.mjs: the same line with
// U+2028/U+2029 written as \u escapes, counted in UTF-8 bytes). UTF-8 bytes of that line fit both. The length of a compact JSON object does not depend on
// its key order, so a span read back with all 14 fields equal gives the same length. A missing span, a missing or
// cut text, a changed number or a lost null changes it. Run it OUTSIDE the timed part.
const FIELDS = ['traceId', 'userId', 'spanId', 'parentSpanId', 'name', 'spanType', 'model', 'startedAt', 'endedAt',
  'inputTokens', 'outputTokens', 'error', 'input', 'output'];
const NUM = new Set(['startedAt', 'endedAt', 'inputTokens', 'outputTokens']);
export const spanLineBytes = s => {
  const o = Object.fromEntries(FIELDS.map(f => {
    const v = s[f] ?? null;
    return [f, v !== null && NUM.has(f) ? Number(v) : v];
  }));
  const line = JSON.stringify(o).replace(/[\u2028\u2029]/g, c => `\\u${c.charCodeAt(0).toString(16)}`);
  return Buffer.byteLength(line) + 1;
};

// rows: the spans one engine call returned for trace t (an entry of truth.q4_traces). Returns [ok, why].
export const checkQ4Trace = (rows, t) => {
  const bytes = rows.reduce((n, s) => n + spanLineBytes(s), 0);
  if (rows.length !== t.spans) return [false, `trace ${t.traceId}: ${rows.length} spans, truth ${t.spans}`];
  if (rows.some(s => s.traceId !== t.traceId)) return [false, `trace ${t.traceId}: a span of another trace`];
  if (bytes !== t.bytes) return [false, `trace ${t.traceId}: spans as JSON are ${bytes} bytes, truth ${t.bytes} (a field came back changed)`];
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
