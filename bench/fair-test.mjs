// Self-test of bench/fair.mjs: the rules every rival harness uses (ANU-70). No engine, no data set: synthetic spans in
// a temp dir. usage: node bench/fair-test.mjs   (exit 1 when a rule is broken)
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { spawnSync, spawn } from 'node:child_process';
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
// A COMPLETE valid result (review B5: the old fixture had no times, an empty snapshot and caches_checked 'x').
const EXTRA = ['Q12', 'Q13', 'Q14', 'Q15', 'Q16a', 'Q16b', 'Q17', 'Q18', 'Q19', 'Q20', 'Q21a', 'Q21b', 'Q22', 'Q23'];
const snapOk = phase => ({ phase, complete: true, problems: [], folder_file_bytes: { bytes: 10 }, folder_allocated_bytes: { bytes: 12 },
  published_file_bytes: { bytes: 8, exact: true, method: 'named files' } });
const CACHE_FIX = { sqlite: { cache_size: -262144 }, lancedb: 'nothing to read back: no cache', magpie: 'nothing to read back: no cache',
  clickhouse: { settings_before_queries: { use_query_cache: '0', use_query_condition_cache: '0' }, events_after_queries: { QueryCacheHits: 0, QueryCacheMisses: 0, QueryConditionCacheHits: 0, QueryConditionCacheMisses: 0 } },
  quickwit: { config_before_queries: { partial_request_cache_capacity: 0, predicate_cache_capacity: 0 }, cache_hits_after_queries: 0 } };
const valid = (harness = 'sqlite', { extras = harness === 'magpie', run = 'R', config = 'C' } = {}) => ({
  queries: Object.fromEntries([...fair.QUERY_IDS, ...(extras ? EXTRA : [])].map(id => [id, { ok: true, status: 'ok', cold_ms: 1, warm_ms: [1, 1, 1, 1, 1, 1, 1] }])),
  ...(harness === 'magpie' ? { runs_per_query: 8, runs_per_query_extra: 8 } : {}),
  disk_contract: disk.DISK_CONTRACT, folder_file_bytes: 10, folder_allocated_bytes: 12, published_file_bytes: 8, published_exact: true,
  disk_inventory: { contract: disk.DISK_CONTRACT, headline_phase: 'after-load', snapshots: [snapOk('after-load'), snapOk('after-queries')] },
  durability: 'RAM', durability_note: 'the tier and its call', caches_checked: CACHE_FIX[harness],
  runtime: ['clickhouse', 'quickwit'].includes(harness) ? { container: { image_id: 'sha256:x' } } : { memory: { query_peak_rss_bytes: 1 } },
  fair_run: { run_id: run, config_sha256: config },
});
const ctx = (extra = {}) => ({ profile: 'p', needles: [], run_id: 'R', config_sha256: 'C', ...extra });
const safe = f => { try { return f(); } catch { return null; } }; // the old helpers can throw on the new arguments
const codesOf = (r, h, c = ctx()) => safe(() => manifest.checkResult(r, h, c)) ?? ['THREW'];
{
  for (const h of ['sqlite', 'magpie', 'clickhouse', 'quickwit'])
    expect(codesOf(valid(h), h).length === 0, `manifest: a complete ${h} result passes (got ${codesOf(valid(h), h)})`);
  const r1 = valid(); delete r1.queries.Q5;
  expect(codesOf(r1, 'sqlite').includes('QUERY_Q5_MISSING'), 'manifest: a missing query is a code');
  const r2 = valid('lancedb'); r2.queries.Q6 = { ok: false, status: 'unsupported', cold_ms: null, warm_ms: [] };
  expect(codesOf(r2, 'lancedb').length === 0, 'manifest: LanceDB Q6 is the one declared unsupported query');
  const r2b = valid(); r2b.queries.Q6 = { ok: false, status: 'unsupported' };
  expect(codesOf(r2b, 'sqlite').includes('UNSUPPORTED_NOT_ALLOWED_Q6'), 'manifest: any other unsupported query fails');
  const r3 = valid('magpie'); r3.queries.Q12 = { ok: false, status: 'fail' };
  expect(codesOf(r3, 'magpie').includes('QUERY_Q12_FAIL'), 'manifest: a failed extra query fails');
  const r4 = valid(); delete r4.disk_contract;
  expect(codesOf(r4, 'sqlite').includes('NO_DISK_CONTRACT'), 'manifest: a result without the disk contract is not publishable');
  const r6 = valid(); delete r6.caches_checked;
  expect(codesOf(r6, 'sqlite').includes('NO_CACHES_CHECKED'), 'manifest: a result without the cache read-back is not publishable');
  const r7 = valid(); r7.queries.Q2.note = 'got PRIVNEEDLE';
  expect(codesOf(r7, 'sqlite', ctx({ needles: ['PRIVNEEDLE'] })).includes('PRIVATE_TEXT'), 'manifest: a needle of a private data set in a result file is a code');
}

// B5: the gate refuses a result that lacks a measurement the protocol asks for, and a reduced-repetition run.
{
  const cut = (what, f, h = 'sqlite') => { const r = valid(h); f(r); return codesOf(r, h); };
  const has = (codes, c) => codes.includes(c);
  expect(has(cut('', r => { delete r.queries.Q3.cold_ms; }), 'QUERY_Q3_TIMES'), 'B5: a query with no cold time is refused');
  expect(has(cut('', r => { r.queries.Q3.warm_ms = [1, 1, 1, 1, 1, 1]; }), 'QUERY_Q3_TIMES'), 'B5: a query with 6 warm times (not 7) is refused');
  expect(has(cut('', r => { r.queries.Q3.warm_ms = [1, 1, 1, 1, 1, 1, NaN]; }), 'QUERY_Q3_TIMES'), 'B5: a warm time that is not a number is refused');
  expect(has(cut('', r => { r.runs_per_query = 2; r.runs_per_query_extra = 2; for (const q of Object.values(r.queries)) q.warm_ms = [1]; }, 'magpie'), 'REDUCED_RUNS'),
    'B5: a Magpie run with MAGPIE_BENCH_RUNS=2 is refused');
  expect(has(cut('', r => { delete r.queries.Q12; }, 'magpie'), 'QUERY_Q12_MISSING'), 'B5: a Magpie result without Q12 is refused');
  expect(has(cut('', r => { r.disk_inventory.snapshots.pop(); }), 'DISK_PHASES'), 'B5: a result without the after-queries snapshot is refused');
  expect(has(cut('', r => { r.disk_inventory.snapshots[0] = { phase: 'after-load', complete: true }; }), 'DISK_INCOMPLETE'), 'B5: a snapshot that is only {complete: true} is refused');
  expect(has(cut('', r => { r.caches_checked = 'x'; }, 'clickhouse'), 'NO_CACHE_EVIDENCE'), 'B5: caches_checked that is not the engine\'s read-back is refused');
  expect(has(cut('', r => { r.caches_checked.events_after_queries.QueryCacheHits = 3; }, 'clickhouse'), 'NO_CACHE_EVIDENCE'), 'B5: a cache hit in the evidence is refused');
  expect(has(cut('', r => { delete r.runtime; }), 'NO_RUNTIME'), 'B5: a result without its runtime record is refused');
  expect(has(cut('', r => { r.published_file_bytes = null; }), 'DISK_PUBLISHED'), 'B5: a null published size with an exact flag is refused');
}

// B4: a result belongs to one run: its run id and config hash must be the manifest's.
{
  expect(codesOf(valid('sqlite', { run: 'OLD' }), 'sqlite').includes('STALE_RESULT'), 'B4: a result of another run is refused');
  expect(codesOf(valid('sqlite', { config: 'OTHER' }), 'sqlite').includes('STALE_RESULT'), 'B4: a result made with another configuration is refused');
  const r = valid(); delete r.fair_run;
  expect(codesOf(r, 'sqlite').includes('STALE_RESULT'), 'B4: a result with no run binding is refused');
}

// finish: every planned step must have run, exited 0 and written a passing result file OF THIS RUN; the runner's own
// checks (cleanup) count too (B3); a stale result under a new step record is refused (B4); every input the plan needs
// must have been hashed at the start (M4).
const finishWith = ({ planned, records, results = {}, manifestExtra = {}, opts = { checkConfig: false } }) => {
  const rdir = fs.mkdtempSync(path.join(os.tmpdir(), 'fair-manifest-'));
  fs.writeFileSync(path.join(rdir, 'manifest-p.json'), JSON.stringify({ contract: 'fair-manifest-1', profile: 'p', private: false, run_id: 'R', config_sha256: 'C', inputs: {}, required_inputs: [], planned, ...manifestExtra }));
  fs.writeFileSync(path.join(rdir, 'steps-p.ndjson'), records.map(x => JSON.stringify(x)).join('\n') + '\n');
  for (const [f, r] of Object.entries(results)) fs.writeFileSync(path.join(rdir, f), JSON.stringify(r));
  const env = process.env.FAIR_PART;
  delete process.env.FAIR_PART;
  const m = safe(() => manifest.finish('p', rdir, opts));
  if (env != null) process.env.FAIR_PART = env;
  fs.rmSync(rdir, { recursive: true, force: true });
  return m;
};
{
  const m = finishWith({ planned: ['sqlite:a', 'duckdb:b', 'tantivy:c'],
    records: [{ step: 'sqlite:a', run_id: 'R', exit: 0, code: 'OK' }, { step: 'duckdb:b', run_id: 'R', exit: 124, code: 'TIMEOUT' }, { step: 'tantivy:c', run_id: 'OLD', exit: 0, code: 'OK' }],
    results: { 'sqlite-a-p.json': valid('sqlite'), 'tantivy-c-p.json': valid('sqlite') } });
  const codes = Object.fromEntries((m?.steps ?? []).map(s => [s.step, s.codes]));
  expect(codes['sqlite:a']?.length === 0 && codes['duckdb:b']?.includes('TIMEOUT') && codes['duckdb:b']?.includes('MISSING_RESULT'),
    `manifest: a time-out is a failure, not a missing number (got ${JSON.stringify(codes)})`);
  expect(codes['tantivy:c']?.includes('NOT_RUN'), 'manifest: a record of another run does not count for this one');
  expect(m?.summary.publishable === false && m.summary.ok === 1, 'manifest: one failed step makes the run not publishable');

  const ok = { step: 'sqlite:a', run_id: 'R', exit: 0, code: 'OK' };
  const stale = finishWith({ planned: ['sqlite:a'], records: [ok], results: { 'sqlite-a-p.json': valid('sqlite', { run: 'OLD' }) } });
  expect(stale?.summary.publishable === false && stale.steps[0].codes.includes('STALE_RESULT'), 'B4: an old result under a new, successful step record is refused');
  const clean = finishWith({ planned: ['sqlite:a'], records: [ok], results: { 'sqlite-a-p.json': valid('sqlite') } });
  expect(clean?.summary.publishable === true, `manifest: a complete run of this run's results is publishable (got ${JSON.stringify(clean?.summary)})`);
  const cfg = finishWith({ planned: ['sqlite:a'], records: [ok], results: { 'sqlite-a-p.json': valid('sqlite') }, opts: {} });
  expect(cfg?.summary.publishable === false && cfg.summary.config_changed === true, 'B4: harness or config files that are not the hashed ones make the run not publishable');
  const cleanup = finishWith({ planned: ['sqlite:a'], records: [ok, { step: 'cleanup:after:clickhouse:x', run_id: 'R', code: 'CLEANUP_FAILED' }], results: { 'sqlite-a-p.json': valid('sqlite') } });
  expect(cleanup?.summary.publishable === false, 'B3: a failed container cleanup in the steps file makes the run not publishable');
  const inputs = finishWith({ planned: ['magpie:z'], records: [{ step: 'magpie:z', run_id: 'R', exit: 0, code: 'OK' }], results: { 'magpie-z-p.json': valid('magpie') },
    manifestExtra: { inputs: { 'spans.ndjson': {}, 'truth.json': {}, 'q4-ref.ndjson': {} }, required_inputs: undefined }, opts: { checkConfig: false, dataDir: os.tmpdir() } });
  expect(inputs?.summary.publishable === false && inputs.summary.inputs_not_hashed?.includes('extra.ndjson') && inputs.summary.inputs_not_hashed?.includes('truth-extra.json'),
    `M4: a plan with Magpie whose extra inputs were not hashed at the start is not publishable (not hashed: ${inputs?.summary.inputs_not_hashed})`);
}

// M4: begin refuses to start when an input the plan reads is not there yet (the runner makes it first).
{
  const d = fs.mkdtempSync(path.join(os.tmpdir(), 'fair-inputs-'));
  const data = path.join(d, 'data'); fs.mkdirSync(data);
  for (const f of ['spans.ndjson', 'truth.json', 'q4-ref.ndjson']) fs.writeFileSync(path.join(data, f), '{}\n');
  let threw = false;
  try { manifest.begin('p-test', path.join(d, 'res'), ['magpie:zstd9-b1048576'], { dataDir: data }); } catch { threw = true; }
  expect(threw, 'M4: begin with a Magpie step and no extra.ndjson / truth-extra.json is refused');
  fs.rmSync(d, { recursive: true, force: true });
}

// ---- Review findings on the shared Docker and store code, with a fake docker on PATH (no Docker is started). ----
const fakeDocker = fs.mkdtempSync(path.join(os.tmpdir(), 'fair-fakedocker-'));
fs.writeFileSync(path.join(fakeDocker, 'docker'), `#!/usr/bin/env node
const fs = require('fs');
const S = process.env.FAKE_DOCKER_STATE, st = JSON.parse(fs.readFileSync(S, 'utf8'));
const args = process.argv.slice(2);
fs.appendFileSync(process.env.FAKE_DOCKER_LOG, JSON.stringify(args) + '\\n');
const save = () => fs.writeFileSync(S, JSON.stringify(st));
const find = ref => st.containers.find(c => c.id === ref || c.name === ref);
const fmt = (f, c) => f.replace(/\\{\\{\\.Id\\}\\}/g, c.id).replace(/\\{\\{\\.State\\.Running\\}\\}/g, String(c.running))
  .replace(/\\{\\{index \\.Config\\.Labels "([^"]+)"\\}\\}/g, (_, k) => c.labels[k] ?? '<no value>');
const cmd = args[0];
if (cmd === 'inspect') {
  if (st.fail?.inspect) process.exit(1);
  const fi = args.findIndex(a => a === '--format' || a === '-f');
  const ref = args[args.length - 1], c = find(ref);
  if (!c || fi < 0) { console.error('Error: No such object: ' + ref); process.exit(1); }
  console.log(fmt(args[fi + 1], c));
  if (st.replaceAfterInspect?.name === c.name) { st.containers = st.containers.filter(x => x !== c); st.containers.push(st.replaceAfterInspect.next); delete st.replaceAfterInspect; save(); }
  process.exit(0);
}
if (cmd === 'ps') {
  if (st.fail?.ps || (st.fail?.ps_after_rm && st.removed?.length)) { console.error('Cannot connect to the Docker daemon'); process.exit(1); }
  const fl = args.find(a => a.startsWith('label='));
  let cs = st.containers;
  if (fl) { const kv = fl.slice(6), i = kv.indexOf('='); cs = cs.filter(c => c.labels[kv.slice(0, i)] === kv.slice(i + 1)); }
  for (const c of cs) console.log(c.id);
  process.exit(0);
}
if (cmd === 'rm') {
  if (st.fail?.rm) process.exit(1);
  let rc = 0;
  for (const ref of args.slice(1).filter(a => !a.startsWith('-'))) {
    const c = find(ref);
    if (!c) { console.error('No such container: ' + ref); rc = 1; continue; }
    st.removed = [...(st.removed ?? []), c.id];
    if (!st.rmKeeps) st.containers = st.containers.filter(x => x !== c);
  }
  save(); process.exit(rc);
}
if (cmd === 'logs') process.exit(0);
process.exit(1); // run, restart, ...: nothing is ever started in a test
`, { mode: 0o755 });
const laneSh = path.join(import.meta.dirname, 'lane.sh');
const withDocker = (state, script, { env = {}, cwd } = {}) => {
  const sf = path.join(fakeDocker, 'state.json'), lf = path.join(fakeDocker, 'calls.ndjson');
  fs.writeFileSync(sf, JSON.stringify(state)); fs.writeFileSync(lf, '');
  const r = spawnSync('bash', ['-c', script], { cwd, encoding: 'utf8', env: { ...process.env, PATH: `${fakeDocker}:${process.env.PATH}`, FAKE_DOCKER_STATE: sf, FAKE_DOCKER_LOG: lf, FAIR_RUN_ID: 'OURS', ...env } });
  const calls = fs.readFileSync(lf, 'utf8').split('\n').filter(Boolean).map(l => JSON.parse(l));
  return { status: r.status, state: JSON.parse(fs.readFileSync(sf, 'utf8')), calls, stderr: r.stderr };
};
const ctr = (id, name, run, running = false) => ({ id, name, running, labels: run ? { 'magpie.fair': '1', 'magpie.fair.run': run } : {} });
const rmCalls = calls => calls.filter(c => c[0] === 'rm').flatMap(c => c.slice(1).filter(a => !a.startsWith('-')));

// B1: a container is removed only when its run label is exactly this run's, and only by the id that was checked.
{
  const free = st => withDocker(st, `. "${laneSh}"; lane_free_name tracestore-x`);
  let r = free({ containers: [ctr('idF', 'tracestore-x', 'OTHER', false)] });
  expect(r.status !== 0 && r.state.containers.some(c => c.id === 'idF') && rmCalls(r.calls).length === 0, `B1: a STOPPED container of another fair run is refused, not removed (status ${r.status}, rm ${rmCalls(r.calls)})`);
  r = free({ containers: [ctr('idF', 'tracestore-x', 'OTHER', true)] });
  expect(r.status !== 0 && r.state.containers.some(c => c.id === 'idF'), 'B1: a running container of another run is refused');
  r = free({ containers: [ctr('idU', 'tracestore-x', null, false)] });
  expect(r.status !== 0 && r.state.containers.some(c => c.id === 'idU'), 'B1: a container with no fair label (the user\'s) is refused');
  r = free({ containers: [ctr('idA', 'tracestore-x', 'OURS', false)] });
  expect(r.status === 0 && JSON.stringify(rmCalls(r.calls)) === '["idA"]', `B1: a container of this run is removed by its id, not by its name (rm ${JSON.stringify(rmCalls(r.calls))})`);
  r = free({ containers: [ctr('idA', 'tracestore-x', 'OURS', false)], replaceAfterInspect: { name: 'tracestore-x', next: ctr('idB', 'tracestore-x', 'OTHER', true) } });
  expect(r.state.containers.some(c => c.id === 'idB') && !rmCalls(r.calls).some(a => a === 'idB' || a === 'tracestore-x'),
    `B1: a container that takes the name after the check is not touched (rm ${JSON.stringify(rmCalls(r.calls))})`);
  r = withDocker({ containers: [ctr('idA', 'a', 'OURS'), ctr('idB', 'b', 'OTHER'), ctr('idC', 'c', 'OURS2')] }, `. "${laneSh}"; lane_rm 0`);
  expect(r.status === 0 && r.state.containers.map(c => c.id).join() === 'idB,idC', `B1: lane_rm removes only the containers of exactly this run (left ${r.state.containers.map(c => c.id)})`);
  const runner = fs.readFileSync(path.join(import.meta.dirname, 'run-fair.sh'), 'utf8');
  expect(!/quit app "Docker"|osascript/.test(runner), 'B1: bench/run-fair.sh never stops the shared Docker daemon');
}

// B3: a docker call that fails is a failed cleanup, never "clean"; a failed cleanup turns a harness's exit into 97.
{
  const rmWith = st => withDocker(st, `. "${laneSh}"; lane_rm 0`);
  expect(rmWith({ containers: [ctr('idA', 'a', 'OURS')], fail: { ps: true } }).status !== 0, 'B3: a failed docker ps is a failed cleanup');
  expect(rmWith({ containers: [ctr('idA', 'a', 'OURS')], fail: { ps_after_rm: true } }).status !== 0, 'B3: a failed docker ps after the removal (the check) is a failed cleanup');
  expect(rmWith({ containers: [ctr('idA', 'a', 'OURS')], fail: { rm: true } }).status !== 0, 'B3: a failed docker rm is a failed cleanup');
  expect(rmWith({ containers: [ctr('idA', 'a', 'OURS')], rmKeeps: true }).status !== 0, 'B3: a container of the run still there after rm is a failed cleanup');
  const t = withDocker({ containers: [ctr('idA', 'a', 'OURS')], fail: { ps: true } }, `. "${laneSh}"; trap lane_trap EXIT; true`);
  expect(t.status === 97, `B3: a harness that passed but whose cleanup failed exits 97 (got ${t.status})`);
}

// B2: a store is checked for its owner BEFORE any file of it changes; a refused step never deletes it.
{
  const storeMod = await import('./fair-store.mjs').catch(() => null);
  const startOf = pid => spawnSync('ps', ['-o', 'lstart=', '-p', String(pid)], { encoding: 'utf8' }).stdout.trim();
  const tree = fs.mkdtempSync(path.join(os.tmpdir(), 'fair-b2-'));
  fs.mkdirSync(path.join(tree, 'bench'));
  for (const f of ['lane.sh', 'fair-store.mjs', 'fair-disk.mjs']) if (fs.existsSync(path.join(import.meta.dirname, f))) fs.copyFileSync(path.join(import.meta.dirname, f), path.join(tree, 'bench', f));
  const foreign = { run_id: 'OTHER', pid: process.pid, pid_start: startOf(process.pid) }; // a live holder: this test process
  const plant = (h, v) => {
    const store = path.join(tree, 'bench', h, '.data', `dev-${v}`);
    fs.mkdirSync(store, { recursive: true });
    fs.writeFileSync(path.join(store, 'sentinel'), 'not yours');
    fs.writeFileSync(`${store}.owner.json`, JSON.stringify(foreign));
    return store;
  };
  for (const [h, v] of [['clickhouse', 'textindex-pos'], ['quickwit', 'default'], ['greptimedb', 'fulltext'], ['openobserve', 'fts'],
    ['postgres', 'gin'], ['paradedb', 'bm25'], ['elasticsearch', 'default'], ['doris', 'inverted']]) {
    fs.mkdirSync(path.join(tree, 'bench', h), { recursive: true });
    fs.copyFileSync(path.join(import.meta.dirname, h, 'run.sh'), path.join(tree, 'bench', h, 'run.sh'));
    const store = plant(h, v);
    const r = withDocker({ containers: [] }, `bash "${path.join(tree, 'bench', h, 'run.sh')}" dev ${v}`, { env: { FAIR_RUN_ID: 'MINE' } });
    expect(r.status !== 0 && fs.existsSync(path.join(store, 'sentinel')), `B2: ${h}/run.sh leaves a store of another live run alone (status ${r.status}, sentinel ${fs.existsSync(path.join(store, 'sentinel'))})`);
  }
  // The runner's cleanup: release removes a store only when its owner record names this run.
  const store = plant('sqlite', 'fts5-os');
  const rel = spawnSync(process.execPath, [path.join(tree, 'bench', 'fair-store.mjs'), 'release', store], { encoding: 'utf8', env: { ...process.env, FAIR_RUN_ID: 'MINE' } });
  expect(rel.status === 3 && fs.existsSync(path.join(store, 'sentinel')), `B2: the runner's release refuses a store it does not own (status ${rel.status})`);
  if (storeMod) {
    const h = path.join(tree, 'bench', 'duckdb');
    fs.mkdirSync(path.join(h, '.data', 'dev-scan'), { recursive: true });
    fs.writeFileSync(path.join(h, '.data', 'dev-scan', 'old'), 'x');
    let threw = false;
    try { storeMod.acquire(h, 'dev', 'scan', { pid: process.pid, run: 'MINE', runner: false }); } catch { threw = true; }
    expect(threw && fs.existsSync(path.join(h, '.data', 'dev-scan', 'old')), 'B2: a store with no owner record is refused, not emptied');
    const s1 = storeMod.acquire(h, 'dev', 'fts', { pid: process.pid, run: 'MINE', runner: true });
    expect(s1.endsWith(path.join('MINE', 'dev-fts')) && fs.readdirSync(s1).length === 0, 'B2: a fair run acquires a store whose path has its run id');
    fs.writeFileSync(`${s1}.ingest.json`, '{}');
    storeMod.release(s1, { run: 'MINE' });
    expect(!fs.existsSync(s1) && !fs.existsSync(`${s1}.ingest.json`) && !fs.existsSync(`${s1}.owner.json`), 'B2: the run removes the store it owns, with its state files');
    const dead = path.join(h, '.data', 'dev-fts');
    fs.mkdirSync(dead, { recursive: true });
    fs.writeFileSync(`${dead}.owner.json`, JSON.stringify({ run_id: 'solo', pid: 999999, pid_start: 'gone' }));
    expect(storeMod.acquire(h, 'dev', 'fts', { pid: process.pid, run: 'solo', runner: false }) === dead, 'B2: a hand run replaces the store of a finished hand run');
  } else expect(false, 'B2: bench/fair-store.mjs (acquire, release) exists');
  fs.rmSync(tree, { recursive: true, force: true });
}

// B4: the runner refuses a setting that changes a variant and that its plan does not name.
{
  const res = fs.mkdtempSync(path.join(os.tmpdir(), 'fair-b4-'));
  const r = spawnSync('sh', [path.join(import.meta.dirname, 'run-fair.sh'), 'dev', 'nodocker'], { encoding: 'utf8', timeout: 60_000,
    env: { ...process.env, PIECES: '1', RESULTS: res } });
  expect(r.status === 2 && /PIECES is set/.test(r.stderr), `B4: bench/run-fair.sh refuses PIECES=1 (status ${r.status})`);
  fs.rmSync(res, { recursive: true, force: true });
}

// B6: a folder that changes while it is measured is never "complete".
{
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'fair-b6-'));
  fs.writeFileSync(path.join(root, 'wal.log'), 'x');
  fs.mkdirSync(path.join(root, 'seg'));
  // Another process appends to a file that was already stat'ed and adds files to a folder already listed, all along.
  const writer = spawn(process.execPath, ['-e', `const fs=require('fs');let i=0;setInterval(()=>{fs.appendFileSync(${JSON.stringify(path.join(root, 'wal.log'))},'y'.repeat(100));fs.writeFileSync(${JSON.stringify(path.join(root, 'seg'))}+'/f'+(i++),'z')},1)`], { stdio: 'ignore' });
  await new Promise(r => setTimeout(r, 200));
  const busy = disk.snapshot({ phase: 'after-load', roots: [root], published: { bytes: null, reason: 'test' } });
  process.kill(writer.pid, 'SIGKILL');
  expect(!busy.complete && busy.folder_file_bytes.bytes === null && busy.problems.includes('UNSTABLE'),
    `B6: a folder written to during the inventory is incomplete (complete ${busy.complete}, problems ${busy.problems})`);
  // A change between the stages of ONE attempt is seen, and the next attempt measures the new state.
  const once = fs.mkdtempSync(path.join(os.tmpdir(), 'fair-b6b-'));
  fs.writeFileSync(path.join(once, 'a'), 'aaaa');
  let n = 0;
  const s = disk.snapshot({ phase: 'after-load', roots: [once], published: { bytes: null, reason: 'test' },
    _between: () => { if (n++ === 0) { fs.appendFileSync(path.join(once, 'a'), 'bbbb'); fs.writeFileSync(path.join(once, 'new'), 'cc'); } } });
  expect(s.complete && s.folder_file_bytes.bytes === 10 && s.folder_file_bytes.files === 2,
    `B6: a change during the first attempt is measured again: W is the new state (got ${s.folder_file_bytes.bytes} bytes, ${s.folder_file_bytes.files} files)`);
  fs.rmSync(root, { recursive: true, force: true });
  fs.rmSync(once, { recursive: true, force: true });
}

// B8: one state for every engine: the headline is after-load with the engine open; a native store measured after its
// close is an extra observation only.
{
  const { DatabaseSync } = await import('node:sqlite');
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'fair-b8-'));
  const db = new DatabaseSync(path.join(root, 'spans.db'));
  db.exec('pragma journal_mode = WAL; create table t (x); insert into t values (1);');
  db.prepare('pragma wal_checkpoint(TRUNCATE)').get();
  const pub = () => ({ bytes: fs.statSync(path.join(root, 'spans.db')).size, exact: true, method: 'db file' });
  const open = disk.snapshot({ phase: 'after-load', roots: [root], rules: disk.RULES.sqlite, published: pub() });
  db.close();
  const closed = disk.snapshot({ phase: 'after-load-closed', roots: [root], rules: disk.RULES.sqlite, published: pub() });
  const after = disk.snapshot({ phase: 'after-queries', roots: [root], rules: disk.RULES.sqlite, published: { bytes: null, reason: 'test' } });
  expect((open.folder_file_bytes.by_kind.wal?.files ?? 0) >= 1 && !closed.folder_file_bytes.by_kind.wal, 'B8: SQLite open has its -wal/-shm files, closed has none: two states, never one column');
  const f = safe(() => disk.diskFields([open, closed, after], { bytes: 1, note: 'n' }));
  expect(f?.disk_inventory.headline_phase === 'after-load' && f.folder_file_bytes === open.folder_file_bytes.bytes, 'B8: the headline is the open after-load snapshot; the closed one is kept as an extra');
  const throws = g => { try { g(); return false; } catch { return true; } };
  expect(throws(() => disk.diskFields([closed, after], { bytes: 1, note: 'n' })), 'B8: a headline taken after the close is refused');
  expect(throws(() => disk.diskFields([open], { bytes: 1, note: 'n' })), 'B8: a result without its after-queries snapshot is refused');
  const mixed = valid(); mixed.disk_inventory.headline_phase = 'after-load-closed'; mixed.disk_inventory.snapshots[0].phase = 'after-load-closed';
  expect(codesOf(mixed, 'sqlite').includes('DISK_PHASES'), 'B8: the manifest refuses a result whose headline is not after-load');
  // The report shows the three sizes only for the common state.
  const rdir = fs.mkdtempSync(path.join(os.tmpdir(), 'fair-b8r-'));
  const mk = (variant, phase) => ({ ...valid(), engine: 'x', variant, profile: 'p', ingest_seconds: 1, ingest_spans_per_sec: 1, disk_bytes: 1, raw_bytes: 10,
    disk_inventory: { ...valid().disk_inventory, headline_phase: phase } });
  fs.writeFileSync(path.join(rdir, 'a.json'), JSON.stringify(mk('open', 'after-load')));
  fs.writeFileSync(path.join(rdir, 'b.json'), JSON.stringify(mk('closed', 'after-load-closed')));
  const out = spawnSync(process.execPath, [path.join(import.meta.dirname, 'report.mjs'), 'p'], { env: { ...process.env, RESULTS: rdir }, encoding: 'utf8' }).stdout;
  const rowOf = v => out.split('\n').find(l => l.startsWith(`| x/${v} |`))?.split('|').map(c => c.trim()) ?? [];
  const head = out.split('\n').find(l => l.startsWith('| engine'))?.split('|').map(c => c.trim()) ?? [];
  const col = head.indexOf('files / raw');
  expect(col > 0 && rowOf('open')[col] === '1.00' && rowOf('closed')[col] === '-', `B8: report.mjs shows W/A/L only for the after-load state (open ${rowOf('open')[col]}, closed ${rowOf('closed')[col]})`);
  fs.rmSync(rdir, { recursive: true, force: true });
  fs.rmSync(root, { recursive: true, force: true });
}

// M1: Quickwit counters that are missing or unreadable are "unknown", never 0 hits.
{
  const qm = await import('./quickwit/metrics.mjs').catch(() => null);
  const line = (c, v) => `quickwit_cache_cache_hits_total{component_name="${c}"} ${v}`;
  const both = `${line('partial_request', 0)}\n${line('predicate', 0)}\n`;
  expect(qm?.cacheHits(200, both).hits === 0, 'M1: both counters at 0 are 0 hits');
  expect(qm?.cacheHits(200, `${line('partial_request', 0)}\n${line('predicate', 3)}\n`).hits === 3, 'M1: a hit is counted');
  expect(qm?.cacheHits(500, both).hits === 'unknown', 'M1: a failed /metrics answer is unknown');
  expect(qm?.cacheHits(200, '').hits === 'unknown', 'M1: an empty /metrics answer is unknown');
  expect(qm?.cacheHits(200, `${line('partial_request', 0)}\n`).hits === 'unknown', 'M1: a missing predicate counter is unknown');
  expect(qm?.cacheHits(200, `${line('partial_request', 0)}\n${line('predicate', 'NaN')}\n`).hits === 'unknown', 'M1: a counter that is not a count is unknown');
  const r = valid('quickwit'); r.caches_checked.cache_hits_after_queries = 'unknown';
  expect(codesOf(r, 'quickwit').includes('NO_CACHE_EVIDENCE'), 'M1: the manifest refuses unknown Quickwit cache hits');
}

// M2: ParadeDB's L is not exact while the pg_search file layout is not verified.
{
  const pg = await import('./postgres/disk.mjs').catch(() => null);
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'fair-m2-'));
  fs.mkdirSync(path.join(root, '18', 'docker', 'base'), { recursive: true });
  fs.writeFileSync(path.join(root, '18', 'docker', 'PG_VERSION'), '18\n');
  fs.writeFileSync(path.join(root, '18', 'docker', 'base', 'rel'), Buffer.alloc(5000));
  const rows = async sql => (/data_directory/.test(sql) ? [{ data_directory: '/var/lib/postgresql/18/docker' }]
    : /spans_bm25/.test(sql) ? [{ b: 1000 }] : [{ total: 4000, tbl: 3000, idx: 1000, lc: 'off', ld: 'log' }]);
  const snap = pg?.paradedbSnapshot ? await pg.paradedbSnapshot(rows, { store: root, phase: 'after-load' }).catch(() => null) : null;
  expect(snap?.published_file_bytes.exact === false && snap.published_file_bytes.bytes === 4000, `M2: ParadeDB's published size is marked a proxy (exact ${snap?.published_file_bytes.exact})`);
  const pgs = pg ? await pg.pgSnapshot(rows, { store: root, phase: 'after-load' }).catch(() => null) : null;
  expect(pgs?.published_file_bytes.exact === true, 'M2: plain Postgres keeps its exact L');
  fs.rmSync(root, { recursive: true, force: true });
}

// M3: an interrupt of the step supervisor stops a leader that ignores SIGINT/SIGTERM within the grace time, and only it.
{
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'fair-m3-'));
  const sentinel = spawn('sleep', ['60'], { detached: true, stdio: 'ignore' }); // not of the step: must stay alive
  const sup = spawn(process.execPath, [path.join(import.meta.dirname, 'fair-step.mjs'), '--seconds', '120', '--grace-ms', '1000', '--out', path.join(tmp, 'out'),
    '--', 'sh', '-c', `trap "" INT TERM; echo $$ > ${tmp}/leader; sleep 120`], { stdio: 'ignore' });
  for (let i = 0; i < 100 && !fs.existsSync(path.join(tmp, 'leader')); i++) await new Promise(r => setTimeout(r, 50));
  const leader = Number(fs.readFileSync(path.join(tmp, 'leader'), 'utf8'));
  const t0 = Date.now();
  sup.kill('SIGTERM');
  const code = await Promise.race([new Promise(r => sup.on('exit', c => r(c))), new Promise(r => setTimeout(() => r('still running'), 15_000))]);
  const alive = pid => { try { process.kill(pid, 0); return true; } catch { return false; } };
  expect(code !== 'still running' && !alive(leader) && Date.now() - t0 < 15_000 && alive(sentinel.pid),
    `M3: an interrupted step ends in the grace time, its stubborn leader gone, an unrelated process alive (exit ${code}, ${Date.now() - t0} ms)`);
  if (code === 'still running') { try { sup.kill('SIGKILL'); } catch {} try { process.kill(-leader, 'SIGKILL'); } catch {} } // only the processes of this test
  try { process.kill(sentinel.pid, 'SIGKILL'); } catch {}
  fs.rmSync(tmp, { recursive: true, force: true });
}
fs.rmSync(fakeDocker, { recursive: true, force: true });

fs.rmSync(dir, { recursive: true, force: true });
console.log(failed ? `${failed} FAILED` : 'all passed');
process.exitCode = failed ? 1 : 0;
