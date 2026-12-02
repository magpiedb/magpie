// Self-test of bench/fair.mjs: the rules every rival harness uses (ANU-70). No engine, no data set: synthetic spans in
// a temp dir. usage: node bench/fair-test.mjs   (exit 1 when a rule is broken)
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { spawnSync } from 'node:child_process';
import * as fair from './fair.mjs';

let failed = 0;
const expect = (cond, what) => {
  console.log(cond ? 'pass' : 'FAIL', what);
  if (!cond) failed++;
};

// A data dir with one Q4 trace of one span.
const span = {
  traceId: 't1', userId: 'u1', spanId: 's1', parentSpanId: null, name: 'agent run', spanType: 'agent_run', model: null,
  startedAt: 1700000000000, endedAt: 1700000000123, inputTokens: 1, outputTokens: 0, error: null, input: 'hello world', output: '',
};
const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'fair-test-'));
const line = JSON.stringify(span);
const t = { traceId: 't1', spans: 1, bytes: Buffer.byteLength(line) + 1 };
fs.writeFileSync(path.join(dir, 'truth.json'), JSON.stringify({ q4_traces: [t] }));
fs.writeFileSync(path.join(dir, 'q4-ref.ndjson'), line + '\n');
fair.useQ4Ref(dir);
const q4 = patch => fair.checkQ4Trace([{ ...span, ...patch }], t)[0];

// Numbers: exact integers, as the Rust checkers (serde_json Value equality).
expect(q4({}) === true, 'Q4: the same span passes');
expect(q4({ inputTokens: '1', startedAt: '1700000000000' }) === true, 'Q4: a driver string of digits is an integer on purpose');
expect(q4({ startedAt: 1700000000000n }) === true, 'Q4: a BigInt of the right value passes');
expect(q4({ inputTokens: true }) === false, 'Q4: boolean true is not the integer 1');
expect(q4({ outputTokens: '' }) === false, 'Q4: an empty string is not the integer 0');
expect(q4({ outputTokens: false }) === false, 'Q4: boolean false is not the integer 0');
expect(q4({ inputTokens: 1.9 }) === false, 'Q4: 1.9 is not 1');
expect(q4({ inputTokens: '1.0' }) === false, 'Q4: the string 1.0 is not an integer string');
expect(q4({ inputTokens: ' 1' }) === false, 'Q4: a string with a space is not an integer string');
expect(q4({ inputTokens: NaN }) === false, 'Q4: NaN is not a number of the data');
expect(q4({ endedAt: Infinity }) === false, 'Q4: Infinity is not a number of the data');
expect(q4({ inputTokens: [1] }) === false, 'Q4: an array is not an integer');
expect(q4({ input: 'hello wored' }) === false, 'Q4: a changed letter of the same length fails');
expect(q4({ model: '' }) === false, 'Q4: an empty string is not null');

// runQueries: the clock stops before the check. A check that takes 100 ms must not show in the time.
const wait = n => { const end = performance.now() + n; while (performance.now() < end); };
const all8 = f => Object.fromEntries(fair.QUERY_IDS.map(id => [id, f]));
{
  const qs = await fair.runQueries(all8(async () => () => { wait(100); return [true, 'ok']; }), { runs: 2 });
  expect(Object.values(qs).every(q => q.ok && q.cold_ms < 50 && q.warm_ms[0] < 50), 'runQueries: a 100 ms check is not in the time');
  const q4 = await fair.runQueries({ ...all8(async () => () => [true, '']), Q4: async () => ({ ms: 7, check: () => { wait(100); return [true, '']; } }) }, { runs: 2 });
  expect(q4.Q4.ok && q4.Q4.cold_ms === 7 && q4.Q4.warm_ms[0] === 7, 'runQueries: Q4 reports its own per-trace time');
  const slow = await fair.runQueries(all8(async () => { wait(60); return () => [true, '']; }), { runs: 2 });
  expect(slow.Q1.cold_ms >= 60, 'runQueries: building the answer is in the time');
}

// exitOnWrong decides by the status, never by the text of a note.
const exitWith = queries => { process.exitCode = 0; fair.exitOnWrong(queries); const c = process.exitCode; process.exitCode = 0; return c; };
const good = () => Object.fromEntries(fair.QUERY_IDS.map(id => [id, { ok: true, status: 'ok', note: '' }]));
expect(exitWith(good()) === 0, 'exitOnWrong: all right exits 0');
expect(exitWith({ ...good(), Q4: { ok: false, status: 'fail', note: 'error: decoding result type is not supported' } }) === 1,
  'exitOnWrong: an error whose text says "not supported" still exits 1');
expect(exitWith({ ...good(), Q6: { ok: false, status: 'unsupported', note: 'not supported: declared' } }) === 0, 'exitOnWrong: a declared unsupported query exits 0');
const { Q5: _q5, ...noQ5 } = good();
expect(exitWith(noQ5) === 1, 'exitOnWrong: a missing query exits 1');

// report.mjs: n/a only for a declared unsupported query; a failed query is FAIL whatever its note says; a missing one is FAIL.
{
  const rdir = fs.mkdtempSync(path.join(os.tmpdir(), 'fair-report-'));
  const q = (ok, status, note = '') => ({ ok, status, cold_ms: 1, warm_ms: [1, 1, 1, 1, 1, 1, 1], note });
  const file = (variant, queries) => fs.writeFileSync(path.join(rdir, `x-${variant}-p.json`), JSON.stringify({
    engine: 'x', variant, profile: 'p', ingest_seconds: 1, ingest_spans_per_sec: 1, disk_bytes: 1, raw_bytes: 1, queries }));
  const base = Object.fromEntries(fair.QUERY_IDS.map(id => [id, q(true, 'ok')]));
  file('err', { ...base, Q4: q(false, 'fail', 'error: a type that is not supported') });
  file('uns', { ...base, Q6: q(false, 'unsupported', 'not supported: declared') });
  const { Q5: _x, ...miss } = base;
  file('miss', miss);
  const out = spawnSync(process.execPath, [path.join(import.meta.dirname, 'report.mjs'), 'p'], { env: { ...process.env, RESULTS: rdir }, encoding: 'utf8' }).stdout;
  const row = v => out.split('\n').find(l => l.startsWith(`| x/${v} |`))?.split('|').map(c => c.trim()) ?? [];
  const cellOf = (v, id) => row(v)[row(v).length - 9 + fair.QUERY_IDS.indexOf(id)];
  expect(cellOf('err', 'Q4') === 'FAIL', `report: an error that says "not supported" is FAIL (got ${cellOf('err', 'Q4')})`);
  expect(cellOf('uns', 'Q6') === 'n/a', `report: a declared unsupported query is n/a (got ${cellOf('uns', 'Q6')})`);
  expect(cellOf('miss', 'Q5') === 'FAIL', `report: a missing query of a new result file is FAIL (got ${cellOf('miss', 'Q5')})`);
  fs.rmSync(rdir, { recursive: true, force: true });
}

// report.mjs, new result files that share the name of an old one (magpie/zstd had Q12 and Q16b declared unsupported in
// old files): a failure must show FAIL, never n/a; a record with no status, or a missing query, is FAIL too.
{
  const rdir = fs.mkdtempSync(path.join(os.tmpdir(), 'fair-report2-'));
  const write = (name, queries) => fs.writeFileSync(path.join(rdir, `${name}.json`), JSON.stringify({
    engine: 'magpie', variant: 'zstd', profile: name, ingest_seconds: 1, ingest_spans_per_sec: 1, disk_bytes: 1, raw_bytes: 1, queries }));
  const okRec = { ok: true, cold_ms: 1, warm_ms: [1, 1, 1, 1, 1, 1, 1], note: '' };
  const base = Object.fromEntries(fair.QUERY_IDS.map(id => [id, { ...okRec, status: 'ok' }]));
  const failQ12 = { ok: false, note: 'error: actual query failed', warm_ms: [] };
  write('pa', { ...base, Q12: failQ12 });                                       // reviewer case 1 (Q1..Q8 with status)
  write('pb', { Q1: { ok: true, status: 'ok', warm_ms: [1] }, Q12: failQ12 });  // reviewer case 2
  write('pc', { ...Object.fromEntries(fair.QUERY_IDS.filter(id => id !== 'Q5').map(id => [id, okRec])) }); // no status at all, Q5 missing
  write('pd', { ...base, Q3: okRec });                                          // one record without a status
  const out = spawnSync(process.execPath, [path.join(import.meta.dirname, 'report.mjs')], { env: { ...process.env, RESULTS: rdir }, encoding: 'utf8' }).stdout;
  // the cell of query id in the table of profile p (Q1..Q8 table, or the Q12..Q23 table)
  const cellIn = (p, id) => {
    const extra = !fair.QUERY_IDS.includes(id);
    const part = out.split('\n### ').find(x => x.startsWith(extra ? `${p}, Q12 to Q23` : `${p} (`)) ?? '';
    const lines = part.split('\n').filter(l => l.startsWith('|'));
    const head = lines[0]?.split('|').map(c => c.trim()) ?? [];
    const row = lines.find(l => l.startsWith('| magpie/zstd |'))?.split('|').map(c => c.trim()) ?? [];
    return row[head.indexOf(id)];
  };
  expect(cellIn('pa', 'Q12') === 'FAIL', `report: a new magpie/zstd Q12 failure is FAIL (got ${cellIn('pa', 'Q12')})`);
  expect(cellIn('pb', 'Q12') === 'FAIL', `report: the same with only Q1 given is FAIL (got ${cellIn('pb', 'Q12')})`);
  expect(cellIn('pc', 'Q5') === 'FAIL', `report: a missing Q5 in a new file without any status is FAIL (got ${cellIn('pc', 'Q5')})`);
  expect(cellIn('pd', 'Q3') === 'FAIL', `report: a record without a status in a new file is FAIL (got ${cellIn('pd', 'Q3')})`);
  expect(cellIn('pd', 'Q1') === '1.00', `report: a record with status ok shows its time (got ${cellIn('pd', 'Q1')})`);
  fs.rmSync(rdir, { recursive: true, force: true });
}

// report.mjs: a pinned old file copied to another folder (by its own name or a new one) is a new file: the old rule
// is only for the pinned name in the repo's own results/ (re-check 2 of ANU-70).
{
  const src = path.join(import.meta.dirname, '../results/magpie-zstd-small.json');
  for (const name of ['magpie-zstd-small.json', 'new-result.json']) {
    const rdir = fs.mkdtempSync(path.join(os.tmpdir(), 'fair-report3-'));
    fs.copyFileSync(src, path.join(rdir, name));
    const out = spawnSync(process.execPath, [path.join(import.meta.dirname, 'report.mjs'), 'small'], { env: { ...process.env, RESULTS: rdir }, encoding: 'utf8' }).stdout;
    const part = out.split('\n### ').find(x => x.startsWith('small, Q12 to Q23')) ?? '';
    const lines = part.split('\n').filter(l => l.startsWith('|'));
    const head = lines[0]?.split('|').map(c => c.trim()) ?? [];
    const got = lines.find(l => l.startsWith('| magpie/zstd |'))?.split('|').map(c => c.trim())[head.indexOf('Q12')];
    expect(got === 'FAIL', `report: a copy of an old file as ${name} in another folder is a new file: Q12 is FAIL (got ${got})`);
    fs.rmSync(rdir, { recursive: true, force: true });
  }
}

// An empty Q4 sample cannot pass: useQ4Ref refuses it.
{
  const e = fs.mkdtempSync(path.join(os.tmpdir(), 'fair-empty-'));
  fs.writeFileSync(path.join(e, 'truth.json'), JSON.stringify({ q4_traces: [] }));
  fs.writeFileSync(path.join(e, 'q4-ref.ndjson'), '');
  let threw = false;
  try { fair.useQ4Ref(e); } catch { threw = true; }
  expect(threw, 'useQ4Ref: an empty truth.q4_traces is refused');
  fs.rmSync(e, { recursive: true, force: true });
  fair.useQ4Ref(dir); // back to the test reference
}

// Private text: an error message can quote the data. The record holds a code, a hash and a length, never the text.
{
  const qs = await fair.runQueries({ ...all8(async () => () => [true, '']), Q2: async () => { throw new Error('could not parse "PRIVTEXT my prompt"'); } }, { runs: 1 });
  expect(qs.Q2.status === 'fail' && !JSON.stringify(qs).includes('PRIVTEXT') && /sha256=[0-9a-f]{16}/.test(qs.Q2.note),
    `runQueries: an error note has no raw text (got ${qs.Q2.note})`);
  const n = fair.errorNote(new Error('PRIVTEXT again'), 'CONFIG_ERROR');
  expect(!n.includes('PRIVTEXT') && n.includes('CONFIG_ERROR'), 'errorNote: a fixed code, no raw text');
}

fs.rmSync(dir, { recursive: true, force: true });
console.log(failed ? `${failed} FAILED` : 'all passed');
process.exitCode = failed ? 1 : 0;
