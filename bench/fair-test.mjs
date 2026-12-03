// Self-test of bench/fair.mjs: the rules every rival harness uses (ANU-70). No engine, no data set: synthetic spans in
// a temp dir. usage: node bench/fair-test.mjs   (exit 1 when a rule is broken)
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { spawnSync } from 'node:child_process';
import * as fair from './fair.mjs';
import * as disk from './fair-disk.mjs';
import * as step from './fair-step.mjs';
import * as manifest from './fair-manifest.mjs';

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

// ---- The disk contract (bench/fair-disk.mjs): three sizes, never a coerced 0, every inode once, links checked. ----
{
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'fair-disk-'));
  const store = path.join(root, 'store');
  fs.mkdirSync(path.join(store, 'wal'), { recursive: true });
  fs.writeFileSync(path.join(store, 'seg.store'), Buffer.alloc(10_000));
  fs.writeFileSync(path.join(store, 'meta.json'), Buffer.alloc(100));
  fs.writeFileSync(path.join(store, 'wal', '1.log'), Buffer.alloc(3_000));
  fs.linkSync(path.join(store, 'seg.store'), path.join(store, 'seg.hardlink')); // the same inode twice
  fs.symlinkSync('seg.store', path.join(store, 'inside.link')); // a link to a file inside the root
  const rules = [[/^wal\//, 'wal'], [/meta\.json$/, 'metadata'], [/./, 'data']];
  const pub = { bytes: 10_000, exact: true, method: 'the named segment file' };
  const snap = disk.snapshot({ phase: 'after-load', roots: [store], rules, published: pub });
  expect(snap.complete && snap.folder_file_bytes.bytes === 13_100, `disk: W counts every file once by inode, symlinks not followed (got ${snap.folder_file_bytes.bytes}, want 13100)`);
  expect(snap.folder_file_bytes.hard_links_counted_once === 1 && snap.folder_file_bytes.symlinks === 1, 'disk: the hard link and the symlink are counted, not added');
  expect(snap.folder_file_bytes.by_kind.wal?.bytes === 3_000 && snap.folder_file_bytes.by_kind.metadata?.bytes === 100 && snap.folder_file_bytes.by_kind.data?.bytes === 10_000,
    `disk: the breakdown by kind (got ${JSON.stringify(snap.folder_file_bytes.by_kind)})`);
  expect(Number.isInteger(snap.folder_allocated_bytes.bytes) && snap.folder_allocated_bytes.bytes > 0, 'disk: A is du of the same roots');
  expect(snap.published_file_bytes.bytes === 10_000 && snap.published_file_bytes.exact === true, 'disk: L is the given published size with its exact flag');
  // The old helper counted the hard link twice: the contract must not.
  expect(fair.pathBytes(store) !== snap.folder_file_bytes.bytes, 'disk: the legacy pathBytes differs (it counts a hard link twice): it is no longer a fair size');

  const throws = f => { try { f(); return false; } catch { return true; } };
  expect(throws(() => disk.snapshot({ phase: 'after-load', roots: [path.join(root, 'gone')], published: pub })), 'disk: a missing root is an error, never 0 bytes');
  expect(throws(() => disk.snapshot({ phase: 'after-load', roots: [store], published: { bytes: null } })), 'disk: a null published size needs its reason');
  expect(throws(() => disk.snapshot({ phase: 'after-load', roots: [store], published: { bytes: 5, method: 'x' } })), 'disk: a published size needs its exact flag');
  expect(throws(() => disk.snapshot({ phase: 'after-load', roots: [store], published: { bytes: -1, exact: true, method: 'x' } })), 'disk: a negative size is refused');
  expect(throws(() => disk.snapshot({ phase: 'before', roots: [store], published: pub })), 'disk: an unknown phase is refused');
  const over = disk.snapshot({ phase: 'after-load', roots: [store], published: { bytes: 1e9, exact: false, method: 'an API figure' } });
  expect(!over.complete && over.problems.includes('PUBLISHED_OVER_FOLDER'), 'disk: a live size over the folder size means the roots miss files: incomplete');

  // A link out of the roots, or to nothing: the inventory is incomplete and W and A are null, not a smaller number.
  const outside = path.join(root, 'outside.bin');
  fs.writeFileSync(outside, Buffer.alloc(50_000));
  fs.symlinkSync(outside, path.join(store, 'out.link'));
  const ext = disk.snapshot({ phase: 'after-load', roots: [store], rules, published: pub });
  expect(!ext.complete && ext.problems.includes('EXTERNAL_LINK') && ext.folder_file_bytes.bytes === null && ext.folder_allocated_bytes.bytes === null,
    `disk: a link to storage outside the roots makes the inventory incomplete (got ${JSON.stringify(ext.problems)}, W ${ext.folder_file_bytes.bytes})`);
  expect(fair.pathBytes(store) > 0, 'disk: the legacy pathBytes would have counted that store silently (the link as 0)');
  fs.unlinkSync(path.join(store, 'out.link')); // rmSync of Node 24 leaves a dangling symlink in place
  fs.symlinkSync(path.join(store, 'no-such-file'), path.join(store, 'dangling.link'));
  expect(disk.snapshot({ phase: 'after-load', roots: [store], published: pub }).problems.includes('DANGLING_LINK'), 'disk: a dangling link makes the inventory incomplete');
  fs.unlinkSync(path.join(store, 'dangling.link'));
  // A link written inside a container names a container path: with the map it resolves inside the roots.
  fs.symlinkSync('/var/lib/engine/seg.store', path.join(store, 'container.link'));
  expect(!disk.snapshot({ phase: 'after-load', roots: [store], published: pub }).complete, 'disk: a container path without its map does not resolve');
  expect(disk.snapshot({ phase: 'after-load', roots: [store], published: pub, linkMap: [['/var/lib/engine', store]] }).complete, 'disk: a container path with its map resolves inside the roots');
  fs.unlinkSync(path.join(store, 'container.link'));

  // namedFiles: a file the manifest names that is missing is an error; each inode once.
  expect(disk.namedFiles([path.join(store, 'seg.store'), path.join(store, 'seg.hardlink')]).bytes === 10_000, 'disk: namedFiles counts an inode once');
  expect(throws(() => disk.namedFiles([path.join(store, 'missing.seg')])), 'disk: namedFiles refuses a missing named file');

  // diskFields and fairFields: the three sizes at the top, the legacy number labelled, the old mixed fields refused.
  const after = disk.snapshot({ phase: 'after-queries', roots: [store], published: { bytes: null, reason: 'not measured' } });
  const f = disk.diskFields([snap, after], { bytes: 123, note: 'what it counted' });
  expect(f.disk_contract === disk.DISK_CONTRACT && f.folder_file_bytes === 13_100 && f.published_exact === true && f.disk_bytes === 123 && f.disk_bytes_legacy.startsWith('LEGACY'),
    'diskFields: the headline is the after-load snapshot; disk_bytes is labelled legacy');
  expect(throws(() => disk.diskFields([after, snap], { bytes: 1, note: 'x' })), 'diskFields: the first snapshot must be after the load');
  expect(throws(() => disk.diskFields([snap], { bytes: 1 })), 'diskFields: the legacy number needs its note');
  const base = { durability: 'RAM', durability_note: '', caches_off: '', caches_checked: 'none' };
  expect(throws(() => fair.fairFields({ ...base, disk: f, disk_live_bytes: 1 })), 'fairFields: the old disk_live_bytes is refused');
  expect(throws(() => fair.fairFields({ ...base, disk_store_bytes: 1, disk_note: 'x' })), 'fairFields: the old disk_store_bytes / disk_note are refused');
  expect(throws(() => fair.fairFields({ ...base, disk: { disk_bytes: 1 } })), 'fairFields: disk must come from diskFields');
  expect(throws(() => fair.fairFields({ ...base, caches_checked: undefined, disk: f })), 'fairFields: caches_checked is required');
  expect(fair.fairFields({ ...base, disk: f }).folder_allocated_bytes === snap.folder_allocated_bytes.bytes, 'fairFields: the disk fields are in the result');

  // The CLI the Rust and Python harnesses call gives the same snapshot.
  const cli = spawnSync(process.execPath, [path.join(import.meta.dirname, 'fair-disk.mjs'), 'snapshot', 'tantivy', 'after-load-closed', JSON.stringify(pub), store], { encoding: 'utf8' });
  const cs = cli.status === 0 ? JSON.parse(cli.stdout) : null;
  expect(cs?.folder_file_bytes.bytes === 13_100 && cs.folder_file_bytes.by_kind.metadata?.bytes === 100, `disk CLI: the same walk (status ${cli.status})`);
  fs.rmSync(root, { recursive: true, force: true });
}

// checkSettings: the query process stops before any timed query when a cache setting is not the one asked for.
{
  let threw = false;
  try { fair.checkSettings({ use_query_cache: 0 }, { use_query_cache: '1' }, 'test'); } catch { threw = true; }
  expect(threw, 'checkSettings: a cache still on stops the harness');
  threw = false;
  try { fair.checkSettings({ use_query_cache: 0 }, {}, 'test'); } catch { threw = true; }
  expect(threw, 'checkSettings: a setting that was not read back stops the harness');
  expect(JSON.stringify(fair.checkSettings({ a: 0 }, { a: '0', b: 2 }, 't')) === '{"a":"0"}', 'checkSettings: returns the values read back');
}

// ---- One step in its own process group (bench/fair-step.mjs): nothing it started may outlive it. ----
{
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'fair-step-'));
  const out = path.join(tmp, 'out.log');
  const alive = pid => { try { process.kill(pid, 0); return true; } catch { return false; } };
  const pidOf = f => Number(fs.readFileSync(path.join(tmp, f), 'utf8'));
  // A harness shell starts a child that ignores SIGTERM and waits for it past the limit.
  let r = await step.runStep({ seconds: 1, out, graceMs: 1000, cmd: 'sh', args: ['-c', `sh -c 'trap "" TERM; echo $$ > ${tmp}/c1; sleep 60' & wait`] });
  expect(r.exit === 124 && r.code === 'TIMEOUT' && !alive(pidOf('c1')), `fair-step: at the time limit the whole group is stopped, a child that ignores SIGTERM too (exit ${r.exit}, child alive ${alive(pidOf('c1'))})`);
  r = await step.runStep({ seconds: 30, out, graceMs: 1000, cmd: 'sh', args: ['-c', `sleep 60 & echo $! > ${tmp}/c2; exit 0`] });
  expect(r.exit === 125 && r.code === 'LEFTOVER_PROCESSES' && r.left_behind === 1 && !alive(pidOf('c2')), `fair-step: a child left behind is a failure and is stopped (exit ${r.exit})`);
  r = await step.runStep({ seconds: 30, out, cmd: 'sh', args: ['-c', 'echo hello; exit 3'] });
  expect(r.exit === 3 && r.code === 'EXIT_3' && fs.readFileSync(out, 'utf8').includes('hello'), 'fair-step: the exit status and the output of the command are kept');
  fs.rmSync(tmp, { recursive: true, force: true });
}

// ---- The manifest (bench/fair-manifest.mjs): fail-closed, fixed codes, no text. ----
{
  const good = () => ({ queries: Object.fromEntries(fair.QUERY_IDS.map(id => [id, { ok: true, status: 'ok' }])), disk_contract: disk.DISK_CONTRACT,
    disk_inventory: { snapshots: [{ complete: true }] }, folder_file_bytes: 1, folder_allocated_bytes: 1, durability: 'RAM', caches_checked: 'x' });
  expect(manifest.checkResult(good(), 'sqlite').length === 0, 'manifest: a complete result passes');
  const r1 = good(); delete r1.queries.Q5;
  expect(manifest.checkResult(r1, 'sqlite').includes('QUERY_Q5_MISSING'), 'manifest: a missing query is a code');
  const r2 = good(); r2.queries.Q6 = { ok: false, status: 'unsupported' };
  expect(manifest.checkResult(r2, 'lancedb').length === 0, 'manifest: LanceDB Q6 is the one declared unsupported query');
  expect(manifest.checkResult(r2, 'duckdb').includes('UNSUPPORTED_NOT_ALLOWED_Q6'), 'manifest: any other unsupported query fails');
  const r3 = good(); r3.queries.Q12 = { ok: false, status: 'fail' };
  expect(manifest.checkResult(r3, 'magpie').includes('QUERY_Q12_FAIL'), 'manifest: a failed extra query fails');
  const r4 = good(); delete r4.disk_contract;
  expect(manifest.checkResult(r4, 'x').includes('NO_DISK_CONTRACT'), 'manifest: a result without the disk contract is not publishable');
  const r5 = good(); r5.disk_inventory.snapshots[0].complete = false;
  expect(manifest.checkResult(r5, 'x').includes('DISK_INCOMPLETE'), 'manifest: an incomplete inventory is not publishable');
  const r6 = good(); delete r6.caches_checked;
  expect(manifest.checkResult(r6, 'x').includes('NO_CACHES_CHECKED'), 'manifest: a result without the cache read-back is not publishable');
  const r7 = good(); r7.queries.Q2.note = 'got PRIVNEEDLE';
  expect(manifest.checkResult(r7, 'x', ['PRIVNEEDLE']).includes('PRIVATE_TEXT'), 'manifest: a needle of a private data set in a result file is a code');

  // finish: every planned step must have run, exited 0 and written a passing result file.
  const rdir = fs.mkdtempSync(path.join(os.tmpdir(), 'fair-manifest-'));
  fs.writeFileSync(path.join(rdir, 'manifest-p.json'), JSON.stringify({ contract: 'fair-manifest-1', profile: 'p', private: false, run_id: 'R', inputs: {}, planned: ['sqlite:a', 'duckdb:b', 'tantivy:c'] }));
  fs.writeFileSync(path.join(rdir, 'steps-p.ndjson'), [
    { step: 'sqlite:a', run_id: 'R', exit: 0, code: 'OK' }, { step: 'duckdb:b', run_id: 'R', exit: 124, code: 'TIMEOUT' },
    { step: 'tantivy:c', run_id: 'OLD', exit: 0, code: 'OK' }].map(x => JSON.stringify(x)).join('\n') + '\n');
  fs.writeFileSync(path.join(rdir, 'sqlite-a-p.json'), JSON.stringify(good()));
  fs.writeFileSync(path.join(rdir, 'tantivy-c-p.json'), JSON.stringify(good()));
  const env = process.env.FAIR_PART;
  delete process.env.FAIR_PART;
  const m = manifest.finish('p', rdir);
  if (env != null) process.env.FAIR_PART = env;
  const codes = Object.fromEntries(m.steps.map(s => [s.step, s.codes]));
  expect(codes['sqlite:a'].length === 0 && codes['duckdb:b'].includes('TIMEOUT') && codes['duckdb:b'].includes('MISSING_RESULT'),
    `manifest: a time-out is a failure, not a missing number (got ${JSON.stringify(codes)})`);
  expect(codes['tantivy:c'].includes('NOT_RUN'), 'manifest: a record of another run does not count for this one');
  expect(m.summary.publishable === false && m.summary.ok === 1, 'manifest: one failed step makes the run not publishable');
  fs.rmSync(rdir, { recursive: true, force: true });
}

fs.rmSync(dir, { recursive: true, force: true });
console.log(failed ? `${failed} FAILED` : 'all passed');
process.exitCode = failed ? 1 : 0;
