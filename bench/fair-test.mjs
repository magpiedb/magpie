// Self-test of bench/fair.mjs: the rules every rival harness uses (ANU-70). No engine, no data set: synthetic spans in
// a temp dir. usage: node bench/fair-test.mjs   (exit 1 when a rule is broken)
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { spawnSync, spawn } from 'node:child_process';
import { pathToFileURL } from 'node:url';
import * as fair from './fair.mjs';
import * as disk from './fair-disk.mjs';
import * as step from './fair-step.mjs';
import * as manifest from './fair-manifest.mjs';

let failed = 0;
const expect = (cond, what) => {
  console.log(cond ? 'pass' : 'FAIL', what);
  if (!cond) failed++;
};

// Review TB1: this suite writes and deletes only inside temp trees it made. A test that runs a real harness script runs
// it in its OWN copy of bench/ (sandbox(): a fresh mkdtemp tree, node_modules/ linked in), never in this checkout, where
// other runs keep their stores. The guard: every entry of this checkout's bench/*/.data that existed before the suite
// must still be there, the same inode, at its end.
// The data (RB5 gap, 2026-12-04): data/ is not in git, and the sandbox once linked this checkout's data/: on a clean
// checkout the harness runs had no data/dev and two RB5 checks failed. Each sandbox now makes its OWN data/dev with
// bench/gen.mjs (75 ms, 3 MB; it needs /usr/share/dict/words, see bench/AGENTS.md "Generated data"): the suite needs no
// data of the checkout and never writes into it (a harness makes q4-ref.ndjson next to the data it reads).
const BENCH = import.meta.dirname;
const realData = () => fs.readdirSync(BENCH).flatMap(h => {
  const d = path.join(BENCH, h, '.data');
  return fs.existsSync(d) ? fs.readdirSync(d).map(n => `${path.join(d, n)}@${fs.lstatSync(path.join(d, n)).ino}`) : [];
});
const realBefore = realData();
const sandbox = () => {
  const base = fs.mkdtempSync(path.join(os.tmpdir(), 'fair-tb1-'));
  const tree = path.join(base, 'tree'), foreign = path.join(base, 'foreign');
  fs.mkdirSync(foreign);
  fs.writeFileSync(path.join(foreign, 'sentinel'), 'not this test\'s tree'); // outside the tree: must survive its cleanup
  fs.cpSync(BENCH, path.join(tree, 'bench'), { recursive: true, filter: s => !/\/(\.data|target|\.venv|node_modules)$/.test(s) });
  fs.symlinkSync(path.join(BENCH, '..', 'node_modules'), path.join(tree, 'node_modules'));
  // The pinned lane's package.json (bench/fair-manifest.mjs plannedVersions reads its LanceDB pin at `begin`).
  fs.copyFileSync(path.join(BENCH, '..', 'package.json'), path.join(tree, 'package.json'));
  fs.mkdirSync(path.join(tree, 'data'));
  const g = spawnSync(process.execPath, [path.join(tree, 'bench', 'gen.mjs'), 'dev', path.join(tree, 'data', 'dev')], { encoding: 'utf8' });
  if (g.status !== 0) throw new Error(`sandbox: node bench/gen.mjs dev failed (it reads /usr/share/dict/words; on Debian or Ubuntu: apt-get install wamerican): ${g.stderr}`);
  return {
    bench: path.join(tree, 'bench'),
    done(what) {
      fs.rmSync(tree, { recursive: true, force: true });
      expect(fs.existsSync(path.join(foreign, 'sentinel')), `TB1: ${what}: the test's cleanup removed its own tree and nothing outside it`);
      fs.rmSync(base, { recursive: true, force: true });
    },
  };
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

// An at-rest snapshot made the only way there is: `rest` on a state file whose load process has exited (a short child).
const deadPid = () => spawnSync(process.execPath, ['-e', 'process.stdout.write(String(process.pid))'], { encoding: 'utf8' }).stdout.trim() | 0;
const restOf = (store, published, rules = []) => {
  const d = fs.mkdtempSync(path.join(os.tmpdir(), 'fair-rest-')), st = path.join(d, 'state.json');
  fs.writeFileSync(st, JSON.stringify({ load_pid: deadPid(), rest: disk.restPlan({ roots: [store], rules, published }) }));
  try { return disk.rest(st); } finally { fs.rmSync(d, { recursive: true, force: true }); }
};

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
  const snap = disk.snapshot({ phase: 'after-queries', roots: [store], rules, published: pub });
  expect(snap.complete && snap.folder_file_bytes.bytes === 13_100, `disk: W counts every file once by inode, symlinks not followed (got ${snap.folder_file_bytes.bytes}, want 13100)`);
  expect(snap.folder_file_bytes.hard_links_counted_once === 1 && snap.folder_file_bytes.symlinks === 1, 'disk: the hard link and the symlink are counted, not added');
  expect(snap.folder_file_bytes.by_kind.wal?.bytes === 3_000 && snap.folder_file_bytes.by_kind.metadata?.bytes === 100 && snap.folder_file_bytes.by_kind.data?.bytes === 10_000,
    `disk: the breakdown by kind (got ${JSON.stringify(snap.folder_file_bytes.by_kind)})`);
  expect(Number.isInteger(snap.folder_allocated_bytes.bytes) && snap.folder_allocated_bytes.bytes > 0, 'disk: A is du of the same roots');
  expect(snap.published_file_bytes.bytes === 10_000 && snap.published_file_bytes.exact === true, 'disk: L is the given published size with its exact flag');
  // The old helper counted the hard link twice: the contract must not.
  expect(fair.pathBytes(store) !== snap.folder_file_bytes.bytes, 'disk: the legacy pathBytes differs (it counts a hard link twice): it is no longer a fair size');

  const throws = f => { try { f(); return false; } catch { return true; } };
  expect(throws(() => disk.snapshot({ phase: 'after-queries', roots: [path.join(root, 'gone')], published: pub })), 'disk: a missing root is an error, never 0 bytes');
  expect(throws(() => disk.snapshot({ phase: 'after-queries', roots: [store], published: { bytes: null } })), 'disk: a null published size needs its reason');
  expect(throws(() => disk.snapshot({ phase: 'after-queries', roots: [store], published: { bytes: 5, method: 'x' } })), 'disk: a published size needs its exact flag');
  expect(throws(() => disk.snapshot({ phase: 'after-queries', roots: [store], published: { bytes: -1, exact: true, method: 'x' } })), 'disk: a negative size is refused');
  expect(throws(() => disk.snapshot({ phase: 'before', roots: [store], published: pub })), 'disk: an unknown phase is refused');
  const over = disk.snapshot({ phase: 'after-queries', roots: [store], published: { bytes: 1e9, exact: false, method: 'an API figure' } });
  expect(!over.complete && over.problems.includes('PUBLISHED_OVER_FOLDER'), 'disk: a live size over the folder size means the roots miss files: incomplete');

  // A link out of the roots, or to nothing: the inventory is incomplete and W and A are null, not a smaller number.
  const outside = path.join(root, 'outside.bin');
  fs.writeFileSync(outside, Buffer.alloc(50_000));
  fs.symlinkSync(outside, path.join(store, 'out.link'));
  const ext = disk.snapshot({ phase: 'after-queries', roots: [store], rules, published: pub });
  expect(!ext.complete && ext.problems.includes('EXTERNAL_LINK') && ext.folder_file_bytes.bytes === null && ext.folder_allocated_bytes.bytes === null,
    `disk: a link to storage outside the roots makes the inventory incomplete (got ${JSON.stringify(ext.problems)}, W ${ext.folder_file_bytes.bytes})`);
  expect(fair.pathBytes(store) > 0, 'disk: the legacy pathBytes would have counted that store silently (the link as 0)');
  fs.unlinkSync(path.join(store, 'out.link')); // rmSync of Node 24 leaves a dangling symlink in place
  fs.symlinkSync(path.join(store, 'no-such-file'), path.join(store, 'dangling.link'));
  expect(disk.snapshot({ phase: 'after-queries', roots: [store], published: pub }).problems.includes('DANGLING_LINK'), 'disk: a dangling link makes the inventory incomplete');
  fs.unlinkSync(path.join(store, 'dangling.link'));
  // A link written inside a container names a container path: with the map it resolves inside the roots.
  fs.symlinkSync('/var/lib/engine/seg.store', path.join(store, 'container.link'));
  expect(!disk.snapshot({ phase: 'after-queries', roots: [store], published: pub }).complete, 'disk: a container path without its map does not resolve');
  expect(disk.snapshot({ phase: 'after-queries', roots: [store], published: pub, linkMap: [['/var/lib/engine', store]] }).complete, 'disk: a container path with its map resolves inside the roots');
  fs.unlinkSync(path.join(store, 'container.link'));

  // namedFiles: a file the manifest names that is missing is an error; each inode once.
  expect(disk.namedFiles([path.join(store, 'seg.store'), path.join(store, 'seg.hardlink')]).bytes === 10_000, 'disk: namedFiles counts an inode once');
  expect(throws(() => disk.namedFiles([path.join(store, 'missing.seg')])), 'disk: namedFiles refuses a missing named file');

  // diskFields and fairFields: the at-rest snapshot first (made only by `rest`), the sizes only in the snapshots, the
  // legacy number labelled, the old mixed fields refused.
  const after = disk.snapshot({ phase: 'after-queries', roots: [store], published: { bytes: null, reason: 'not measured' } });
  const atRestSnap = restOf(store, pub);
  const f = atRestSnap && disk.diskFields([atRestSnap, after], { bytes: 123, note: 'what it counted' });
  expect(f?.disk_contract === disk.DISK_CONTRACT && f.disk_inventory.snapshots[0].folder_file_bytes.bytes === 13_100 && f.disk_bytes === 123 && f.disk_bytes_legacy.startsWith('LEGACY'),
    '[new API] diskFields: the headline is the at-rest snapshot; disk_bytes is labelled legacy');
  expect(f && !('folder_file_bytes' in f) && !('published_file_bytes' in f), '[new API] diskFields: the sizes are only in the snapshot (one source)');
  expect(throws(() => disk.diskFields([after, atRestSnap], { bytes: 1, note: 'x' })), 'diskFields: the first snapshot must be the at-rest one');
  expect(throws(() => disk.diskFields([atRestSnap], { bytes: 1, note: 'x' })), 'diskFields: the after-queries snapshot is required');
  expect(throws(() => disk.diskFields([atRestSnap, after], { bytes: 1 })), 'diskFields: the legacy number needs its note');
  const base = { durability: 'RAM', durability_note: '', caches_off: '', caches_checked: 'none' };
  expect(throws(() => fair.fairFields({ ...base, disk: f, disk_live_bytes: 1 })), 'fairFields: the old disk_live_bytes is refused');
  expect(throws(() => fair.fairFields({ ...base, disk_store_bytes: 1, disk_note: 'x' })), 'fairFields: the old disk_store_bytes / disk_note are refused');
  expect(throws(() => fair.fairFields({ ...base, disk: { disk_bytes: 1 } })), 'fairFields: disk must come from diskFields');
  expect(throws(() => fair.fairFields({ ...base, caches_checked: undefined, disk: f })), 'fairFields: caches_checked is required');
  expect(f && fair.fairFields({ ...base, disk: f }).disk_inventory?.snapshots.length === 2, '[new API] fairFields: the disk fields are in the result');

  // The CLI the Rust and Python harnesses call gives the same snapshot.
  const cli = spawnSync(process.execPath, [path.join(import.meta.dirname, 'fair-disk.mjs'), 'snapshot', 'tantivy', 'after-queries', JSON.stringify(pub), store], { encoding: 'utf8' });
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
// Labels: a test marked [red on 6d0b7a3] failed on 6d0b7a3 (the commit the third review read) because of the defect it
// names, through the same public call, never because a symbol was missing; a CONTROL passed on both (the comparison is
// in ae694dc, the commit that added them). The suite now calls this tree's API only: it no longer runs on 6d0b7a3.
// Tests marked [new API] check a new mechanism and are not claimed as failing-first evidence. Labels [red on 3d3475f]
// are the second review's: they failed on 3d3475f (that comparison is in the commit that added them).
const HEAD = 'at-rest';
const EXTRA = ['Q12', 'Q13', 'Q14', 'Q15', 'Q16a', 'Q16b', 'Q17', 'Q18', 'Q19', 'Q20', 'Q21a', 'Q21b', 'Q22', 'Q23'];
const LANE = { SERVER_MEM: '6g', SERVER_CPUS: '8' };
const SERVER_H = ['clickhouse', 'quickwit', 'greptimedb', 'postgres', 'paradedb', 'elasticsearch', 'doris', 'openobserve'];
// The cache evidence each harness writes (the shapes of its code), complete.
const CACHE_FIX = {
  magpie: 'nothing to read back: no answer cache exists in magpiedb', tantivy: 'nothing to read back: no answer cache', lancedb: 'nothing to read back: no answer cache',
  sqlite: { note: 'n', cache_size: -262144, mmap_size: 0 }, duckdb: { note: 'n', access_mode: 'read_only' }, chdb: { use_query_cache: 0, use_query_condition_cache: 0 },
  clickhouse: { settings_before_queries: { use_query_cache: '0', use_query_condition_cache: '0' }, events_after_queries: { QueryCacheHits: 0, QueryCacheMisses: 0, QueryConditionCacheHits: 0, QueryConditionCacheMisses: 0 } },
  quickwit: { config_before_queries: { partial_request_cache_capacity: 0, predicate_cache_capacity: 0 }, cache_hits_after_queries: 0, counters_after_queries: [] },
  greptimedb: { 'region_engine.mito.selector_result_cache_size': 0, 'region_engine.mito.range_result_cache_size': 0, 'region_engine.mito.prefilter_result_cache_size': 0, 'region_engine.mito.index.result_cache_size': 0 },
  postgres: { statement: 's', pg_settings: { shared_buffers: '1536MB', effective_cache_size: '4608MB', work_mem: '64MB', maintenance_work_mem: '1GB', max_wal_size: '8GB' } },
  paradedb: { statement: 's', pg_settings: { shared_buffers: '1536MB', effective_cache_size: '4608MB', work_mem: '64MB', maintenance_work_mem: '1GB', max_wal_size: '8GB' }, paradedb_settings: { 'paradedb.enable_custom_scan': 'on' } },
  elasticsearch: { index_settings: { 'index.requests.cache.enable': 'false', 'index.queries.cache.enabled': 'false' }, counters_before_queries: { request_cache_hits: 0, query_cache_hits: 0 }, counters_after_queries: { request_cache_hits: 0, query_cache_hits: 0 } },
  doris: { enable_sql_cache: 'false', enable_query_cache: 'false', enable_condition_cache: 'false', enable_inverted_index_query_cache: 'false' },
  openobserve: { server: { streaming_aggregation_enabled: false }, counters_before_queries: { result_cache_items: 0, aggregation_cache_items: 0, inverted_index_result_cache_files: 0 },
    counters_after_queries: { result_cache_items: 0, aggregation_cache_items: 0, inverted_index_result_cache_files: 0 },
    container_env: { ZO_RESULT_CACHE_ENABLED: 'false', ZO_INVERTED_INDEX_RESULT_CACHE_ENABLED: 'false', ZO_FEATURE_QUERY_STREAMING_AGGS: 'false' } },
};
// What `rest` records for a server that it stopped cleanly (review TB3).
const CLEAN_STOP = { running_before_stop: true, exit_code: 0, oom_killed: false, error: '', stop_ms: 1200, stop_timeout_s: 300 };
const snapFix = (phase, server) => ({ phase, complete: true, problems: [], folder_file_bytes: { bytes: 10 }, folder_allocated_bytes: { bytes: 12 },
  published_file_bytes: { bytes: 8, exact: true, method: 'named files' },
  ...(phase === HEAD ? { lifecycle: { load_process: 'exited', load_pid: 1, server: server ? 'stopped' : 'none', ...(server ? { container: 'cid1', shutdown: { ...CLEAN_STOP } } : {}) } } : {}) });
// The versions of the pinned plan (review TM2).
const PINNED = manifest.plannedVersions('pinned');
// A COMPLETE valid result of a harness, as this tree's contract asks: the sizes only in the snapshots, as the harnesses
// write them (diskFields).
const valid = (harness = 'sqlite', { run = 'R', config = 'C' } = {}) => {
  const server = SERVER_H.includes(harness);
  return {
    engine: harness, profile: 'p', variant: 'v',
    queries: Object.fromEntries([...fair.QUERY_IDS, ...(harness === 'magpie' ? EXTRA : [])].map(id => [id, { ok: true, status: 'ok', cold_ms: 1, warm_ms: [1, 1, 1, 1, 1, 1, 1] }])),
    ...(harness === 'magpie' ? { runs_per_query: 8, runs_per_query_extra: 8 } : {}),
    ingest_seconds: 1.5, ingest_spans_per_sec: 1, raw_bytes: 100,
    disk_contract: disk.DISK_CONTRACT,
    disk_inventory: { contract: disk.DISK_CONTRACT, headline_phase: HEAD, snapshots: [snapFix(HEAD, server), snapFix('after-queries', server)] },
    durability: 'RAM', durability_note: 'the tier and its call', caches_checked: structuredClone(CACHE_FIX[harness]),
    ...(harness === 'lancedb' ? { packages: { '@lancedb/lancedb': PINNED.lancedb } } : {}),
    runtime: server ? { container: { id: 'cid1', image_ref: PINNED.images?.[harness], image_id: 'sha256:x',
      repo_digests: [`img@${manifest.digestOf(PINNED.images?.[harness]) ?? 'sha256:y'}`],
      memory_bytes: 6442450944, memory_swap_bytes: 6442450944, nano_cpus: 8e9, docker_vm: { id: 'D1' } } }
      : { memory: { ingest_peak_rss_bytes: 1, query_peak_rss_bytes: 1 } },
    fair_run: { run_id: run, config_sha256: config },
  };
};
const ctx = (extra = {}) => ({ profile: 'p', variant: 'v', needles: [], run_id: 'R', config_sha256: 'C', raw_bytes: 100, lane: LANE, ...extra });
const codesOf = (r, h, c = ctx()) => { try { return manifest.checkResult(r, h, c); } catch (e) { return [`THREW ${e.message}`]; } };
const throwsAny = f => { try { f(); return false; } catch { return true; } };
{
  for (const h of Object.keys(CACHE_FIX).filter(x => x !== 'doris')) // Doris: no clean stop exists (TB3), see below
    expect(codesOf(valid(h), h, ctx({ versions: PINNED })).length === 0, `CONTROL manifest: a complete ${h} result passes (got ${codesOf(valid(h), h, ctx({ versions: PINNED }))})`);
  const r1 = valid(); delete r1.queries.Q5;
  expect(codesOf(r1, 'sqlite').includes('QUERY_Q5_MISSING'), 'CONTROL manifest: a missing query is a code');
  const r2 = valid('lancedb'); r2.queries.Q6 = { ok: false, status: 'unsupported', cold_ms: null, warm_ms: [] };
  expect(codesOf(r2, 'lancedb').length === 0, 'CONTROL manifest: LanceDB Q6 is the one declared unsupported query');
  const r2b = valid(); r2b.queries.Q6 = { ok: false, status: 'unsupported' };
  expect(codesOf(r2b, 'sqlite').includes('UNSUPPORTED_NOT_ALLOWED_Q6'), 'CONTROL manifest: any other unsupported query fails');
  const r3 = valid('magpie'); r3.queries.Q12 = { ok: false, status: 'fail' };
  expect(codesOf(r3, 'magpie').includes('QUERY_Q12_FAIL'), 'CONTROL manifest: a failed extra query fails');
  const r4 = valid(); delete r4.disk_contract;
  expect(codesOf(r4, 'sqlite').includes('NO_DISK_CONTRACT'), 'CONTROL manifest: a result without the disk contract is refused');
  const r7 = valid(); r7.queries.Q2.note = 'got PRIVNEEDLE';
  expect(codesOf(r7, 'sqlite', ctx({ needles: ['PRIVNEEDLE'] })).includes('PRIVATE_TEXT'), 'CONTROL manifest: a needle of a private data set in a result file is a code');
  const cut = (f, h = 'sqlite') => { const r = valid(h); f(r); return codesOf(r, h); };
  expect(cut(r => { delete r.queries.Q3.cold_ms; }).includes('QUERY_Q3_TIMES'), 'CONTROL B5: a query with no cold time is refused');
  expect(cut(r => { r.runs_per_query = 2; r.runs_per_query_extra = 2; }, 'magpie').includes('REDUCED_RUNS'), 'CONTROL B5: a Magpie run with 2 repetitions is refused');
  expect(cut(r => { r.fair_run.run_id = 'OLD'; }).includes('STALE_RESULT'), 'CONTROL B4: a result of another run is refused');
}

// RB3: a gate that accepts no evidence is no gate.
{
  const cut = (f, h = 'sqlite', c = ctx()) => { const r = valid(h); f(r); return codesOf(r, h, c); };
  // OO7 (2026-12-05): OpenObserve Q7 may be unsupported only on a data set where no span has an error (truth q7_traces 0:
  // its schema then has no `error` field and its SQL refuses the filter); anywhere else, or for another engine, refused.
  const q7u = (h, truth) => cut(r => { r.queries.Q7 = { ok: false, status: 'unsupported', cold_ms: null, warm_ms: [], note: 'not supported: x' }; }, h, ctx({ truth }))
    .includes('UNSUPPORTED_NOT_ALLOWED_Q7');
  expect(!q7u('openobserve', { q7_traces: 0 }), '[red on 8138007] OO7: OpenObserve Q7 unsupported where the truth has no Q7 trace (no span has an error) is allowed');
  expect(q7u('openobserve', { q7_traces: 5 }) && q7u('openobserve', undefined) && q7u('elasticsearch', { q7_traces: 0 }),
    'CONTROL OO7: refused where the truth has Q7 traces, without a truth, or for another engine');
  // OO (2026-12-05): the open-source build of OpenObserve v1.2.0 has no streaming_aggregation_enabled in its config answer
  // (enterprise only): null with build_type opensource passes with the counters and the env; any other build, or true, is refused.
  const oo = server => cut(r => { r.caches_checked.server = server; }, 'openobserve').includes('NO_CACHE_EVIDENCE');
  expect(!oo({ streaming_aggregation_enabled: null, build_type: 'opensource' }), '[red on 439afa3] OO: an open-source build without the switch in its answer passes on its counters and env');
  expect(oo({ streaming_aggregation_enabled: null, build_type: 'enterprise' }) && oo({ streaming_aggregation_enabled: true, build_type: 'opensource' }) && oo({}),
    'CONTROL OO: no switch in an enterprise build, a switch that is on, or no record: refused');
  expect(cut(r => { r.caches_checked.counters_before_queries = {}; r.caches_checked.counters_after_queries = {}; delete r.caches_checked.container_env; }, 'openobserve').includes('NO_CACHE_EVIDENCE'),
    '[red on 3d3475f] RB3: OpenObserve cache evidence of EMPTY counter objects and no container env is refused');
  expect(cut(r => { delete r.caches_checked.events_after_queries.QueryCacheHits; }, 'clickhouse').includes('NO_CACHE_EVIDENCE'), 'CONTROL RB3: ClickHouse evidence without one of its four cache events is refused');
  expect(cut(r => { r.caches_checked = { pg_settings: {} }; }, 'postgres').includes('NO_CACHE_EVIDENCE'), 'CONTROL RB3: Postgres evidence of an empty pg_settings object is refused');
  expect(cut(r => { delete r.ingest_seconds; }).includes('NO_INGEST_TIME'), '[red on 3d3475f] RB3: a result without its ingest time is refused');
  expect(cut(r => { r.raw_bytes = 99; }).includes('RAW_BYTES'), '[red on 3d3475f] RB3: raw bytes that are not those of the hashed input are refused');
  expect(cut(r => { delete r.runtime.container.memory_bytes; }, 'clickhouse').includes('NO_RUNTIME'), '[red on 3d3475f] RB3: a server result without the memory limit Docker applied is refused');
  expect(cut(r => { r.runtime.container.nano_cpus = 4e9; }, 'clickhouse').includes('NO_RUNTIME'), '[red on 3d3475f] RB3: a server result whose CPU limit is not the lane\'s is refused');
  expect(cut(r => { r.folder_file_bytes = 999; r.published_file_bytes = 999; }).includes('HEADLINE_MISMATCH'), '[red on 3d3475f] RB3: top-level sizes that differ from the snapshot are refused');
  // RB2 (identity): a result for another variant (MAGPIE_MASK makes "<variant>+mask") or engine or profile is refused.
  expect(cut(r => { r.variant = 'v+mask'; }, 'magpie').includes('IDENTITY'), '[red on 3d3475f] RB2: a result whose variant is not the planned one (+mask) is refused');
  expect(cut(r => { r.engine = 'duckdb'; }).includes('IDENTITY'), '[red on 3d3475f] RB2: a result of another engine under the step is refused');
  expect(cut(r => { r.profile = 'other'; }).includes('IDENTITY'), '[red on 3d3475f] RB2: a result of another profile is refused');
  // RB5 (lifecycle): the headline needs the at-rest record (load process exited, server stopped), not only a phase name.
  expect(cut(r => { delete r.disk_inventory.snapshots[0].lifecycle; }).includes('DISK_PHASES'), '[red on 3d3475f] RB5: a headline snapshot without its lifecycle record is refused');
  expect(cut(r => { r.disk_inventory.snapshots[0].lifecycle.server = 'running'; }, 'clickhouse').includes('DISK_PHASES'), '[red on 3d3475f] RB5: a server measured while it runs is refused');
  // TB3: only a clean shutdown is the common at-rest state.
  const stop = (h, d) => cut(r => { Object.assign(r.disk_inventory.snapshots[0].lifecycle.shutdown, d); }, h).includes('UNCLEAN_SHUTDOWN');
  expect(stop('clickhouse', { exit_code: 137 }), '[red on 6d0b7a3] TB3: a server killed at the end of the stop time (exit 137) is refused');
  expect(stop('clickhouse', { oom_killed: true }), '[red on 6d0b7a3] TB3: an OOM-killed server is refused');
  expect(stop('clickhouse', { running_before_stop: false, exit_code: 0 }), '[red on 6d0b7a3] TB3: a server that had already exited before the stop is refused');
  expect(stop('clickhouse', { stop_ms: 300_000 }), '[red on 6d0b7a3] TB3: a stop that took the whole stop time is refused');
  expect(cut(r => { delete r.disk_inventory.snapshots[0].lifecycle.shutdown; }, 'clickhouse').includes('UNCLEAN_SHUTDOWN'), '[red on 6d0b7a3] TB3: a server result without its shutdown record is refused');
  expect(!stop('elasticsearch', { exit_code: 143 }) && stop('postgres', { exit_code: 143 }), '[new API] TB3: 143 is clean only for the JVM of Elasticsearch');
  expect(stop('doris', {}), '[new API] TB3: no Doris stop is clean (its image stops FE and BE with SIGKILL)');
  // TM1: the container record names the Docker daemon.
  expect(cut(r => { delete r.runtime.container.docker_vm; }, 'clickhouse').includes('NO_RUNTIME'), '[red on 6d0b7a3] TM1: a server result without the id of its Docker daemon is refused');
  // TM2: the image or package version is the plan's.
  const ver = (h, f) => cut(f, h, ctx({ versions: PINNED })).includes('VERSION_NOT_PLANNED');
  expect(ver('postgres', r => { r.runtime.container.image_ref = 'postgres:17'; }), '[red on 6d0b7a3] TM2: a Postgres result of an image the pinned plan did not choose is refused');
  expect(ver('lancedb', r => { r.packages['@lancedb/lancedb'] = '0.1.0'; }), '[red on 6d0b7a3] TM2: a LanceDB result of a package the pinned plan did not choose is refused');
  // PIN (2026-12-04): every server image of both lanes is pinned by its tag AND its digest, and a result must show that
  // digest among the repo digests of the image that ran.
  const unpinned = ['pinned', 'latest'].flatMap(l => Object.entries(manifest.plannedVersions(l).images)
    .filter(([, ref]) => !/^[^@\s]+:[^@\s/]+@sha256:[0-9a-f]{64}$/.test(ref)).map(([h, ref]) => `${l}:${h}=${ref}`));
  expect(unpinned.length === 0, `[red on bd2685c] PIN: every server image of both lanes is pinned by tag and digest (not: ${unpinned.join(', ') || 'none'})`);
  expect(ver('clickhouse', r => { r.runtime.container.repo_digests = ['clickhouse/clickhouse-server@sha256:' + '0'.repeat(64)]; }),
    '[red on bd2685c] PIN: a result whose image has another digest than the pin is refused');
  expect(!ver('clickhouse', () => {}), 'CONTROL PIN: a result with the pinned image and digest passes');
}

// The report reads the sizes from the snapshot, one source (RB3).
{
  const rdir = fs.mkdtempSync(path.join(os.tmpdir(), 'fair-report-rb3-'));
  const r = { ...valid(), engine: 'x', variant: 'one', profile: 'p', raw_bytes: 10, disk_bytes: 1 };
  r.folder_file_bytes = 999; // a top-level copy that differs from the snapshot (W = 10)
  fs.writeFileSync(path.join(rdir, 'a.json'), JSON.stringify(r));
  const out = spawnSync(process.execPath, [path.join(import.meta.dirname, 'report.mjs'), 'p'], { env: { ...process.env, RESULTS: rdir }, encoding: 'utf8' }).stdout;
  const head = out.split('\n').find(l => l.startsWith('| engine'))?.split('|').map(c => c.trim()) ?? [];
  const row = out.split('\n').find(l => l.startsWith('| x/one |'))?.split('|').map(c => c.trim()) ?? [];
  expect(row[head.indexOf('files / raw')] === '1.00', `[red on 3d3475f] RB3: report.mjs prints W from the snapshot (10/10), not a top-level copy (got ${row[head.indexOf('files / raw')]})`);
  fs.rmSync(rdir, { recursive: true, force: true });
}

// finish: every planned step must have run, exited 0 and written a passing result file OF THIS RUN, and every runner
// check the plan needs must be recorded and passed (RB3).
const checksOf = (steps, code = 'OK') => steps.flatMap(st => [{ step: `containers:${st}`, run_id: 'R', code }, { step: `root:${st}`, run_id: 'R', code }]);
const finishWith = ({ planned, records, results = {}, manifestExtra = {}, opts = { checkConfig: false } }) => {
  const rdir = fs.mkdtempSync(path.join(os.tmpdir(), 'fair-manifest-'));
  fs.writeFileSync(path.join(rdir, 'manifest-p.json'), JSON.stringify({ contract: 'fair-manifest-1', profile: 'p', private: false, run_id: 'R', config_sha256: 'C',
    inputs: { 'spans.ndjson': { bytes: 100 } }, required_inputs: [], server_lane: LANE, versions: PINNED, planned,
    untimed: false, heavy_wrap: null, quiet_gate: { max_load: 12, timed_max_load: 2, min_free_pct: 40 }, ...manifestExtra }));
  fs.writeFileSync(path.join(rdir, 'steps-p.ndjson'), records.map(x => JSON.stringify(x)).join('\n') + '\n');
  for (const [f, r] of Object.entries(results)) fs.writeFileSync(path.join(rdir, f), JSON.stringify(r));
  const env = process.env.FAIR_PART;
  delete process.env.FAIR_PART;
  let m = null;
  try { m = manifest.finish('p', rdir, { checkConfig: false, dataDir: rdir, ...opts }); } catch (e) { m = { error: e.message }; }
  if (env != null) process.env.FAIR_PART = env;
  fs.rmSync(rdir, { recursive: true, force: true });
  return m;
};
{
  // the step started at a load the gate accepted for a timed run (bench/fair-step.mjs `gate`)
  const ok = { step: 'sqlite:v', run_id: 'R', exit: 0, code: 'OK', gate: { load: 1.1, free: 70, max_load: 2 } };
  const res = { 'sqlite-v-p.json': valid('sqlite') };
  const noInput = { inputs: {} };
  const clean = finishWith({ planned: ['sqlite:v'], records: [ok, ...checksOf(['sqlite:v'])], results: res, manifestExtra: noInput });
  expect(clean?.summary?.publishable === true, `CONTROL manifest: a complete run with its runner checks is publishable (got ${JSON.stringify(clean?.summary ?? clean)})`);
  const none = finishWith({ planned: ['sqlite:v'], records: [ok], results: res, manifestExtra: noInput });
  expect(none?.summary?.publishable === false, '[red on 3d3475f] RB3: a run with NO runner-check records is not publishable');
  const failedCheck = finishWith({ planned: ['sqlite:v'], records: [ok, ...checksOf(['sqlite:v'], 'CLEANUP_FAILED')], results: res, manifestExtra: noInput });
  expect(failedCheck?.summary?.publishable === false, 'CONTROL B3: a failed runner check makes the run not publishable');
  const m = finishWith({ planned: ['sqlite:v', 'duckdb:b', 'tantivy:c'],
    records: [ok, { step: 'duckdb:b', run_id: 'R', exit: 124, code: 'TIMEOUT' }, { step: 'tantivy:c', run_id: 'OLD', exit: 0, code: 'OK' }, ...checksOf(['sqlite:v', 'duckdb:b', 'tantivy:c'])],
    results: res, manifestExtra: noInput });
  const codes = Object.fromEntries((m?.steps ?? []).map(st => [st.step, st.codes]));
  expect(codes['duckdb:b']?.includes('TIMEOUT') && codes['duckdb:b']?.includes('MISSING_RESULT') && codes['tantivy:c']?.includes('NOT_RUN') && m?.summary.publishable === false,
    `CONTROL manifest: a time-out and a record of another run are failures (got ${JSON.stringify(codes)})`);
  const stale = finishWith({ planned: ['sqlite:v'], records: [ok, ...checksOf(['sqlite:v'])], results: { 'sqlite-v-p.json': valid('sqlite', { run: 'OLD' }) }, manifestExtra: noInput });
  expect(stale?.summary?.publishable === false, 'CONTROL B4: an old result under a new, successful step record is refused');
  // F1 (review of 926e036): `publishable` knows whether the machine was quiet. A timed run is not publishable with a
  // heavy-job wrapper (other sessions run), with gate limits other than the defaults, or with a step that started at a
  // load of 2 or more (Rule 2) or has no gate reading. An untimed run is never publishable anyway (UNTIMED).
  const quiet = (extra, records = [ok]) => finishWith({ planned: ['sqlite:v'], records: [...records, ...checksOf(['sqlite:v'])], results: res, manifestExtra: { ...noInput, ...extra } });
  const codesF1 = m => [...(m?.steps?.[0]?.codes ?? []), ...Object.keys(m?.summary?.codes ?? {})];
  const wrap = quiet({ heavy_wrap: '/x/slot.sh' });
  expect(wrap?.summary?.publishable === false && codesF1(wrap).includes('HEAVY_WRAP'), `[red on 926e036] F1: a timed run under a heavy-job wrapper is not publishable (HEAVY_WRAP) (got ${JSON.stringify(wrap?.summary?.codes)})`);
  const loose = quiet({ quiet_gate: { max_load: 12, timed_max_load: 1000, min_free_pct: 40 } });
  expect(loose?.summary?.publishable === false && codesF1(loose).includes('QUIET_GATE_CHANGED'), `[red on 926e036] F1: a timed run whose gate limit was raised is not publishable (QUIET_GATE_CHANGED) (got ${JSON.stringify(loose?.summary?.codes)})`);
  const busy = quiet({}, [{ ...ok, gate: { load: 11.9, free: 70, max_load: 12 } }]);
  expect(busy?.summary?.publishable === false && codesF1(busy).includes('BUSY_AT_START'), `[red on 926e036] F1: a timed step that started at a load of 11.9 is not publishable (BUSY_AT_START) (got ${JSON.stringify(busy?.summary?.codes)})`);
  const blind = quiet({}, [{ ...ok, gate: undefined }]);
  expect(blind?.summary?.publishable === false && codesF1(blind).includes('NO_GATE_RECORD'), `[red on 926e036] F1: a timed step with no gate reading is not publishable (NO_GATE_RECORD) (got ${JSON.stringify(blind?.summary?.codes)})`);
  // PZ: a pieces run's Magpie result is <variant>-pieces with variant <variant>+pieces and pieces true; a flag that differs
  // from the plan is PIECES_MISMATCH.
  const mrec = { step: 'magpie:v', run_id: 'R', exit: 0, code: 'OK', gate: { load: 1.1, free: 70, max_load: 2 } };
  const mres = extra => ({ ...valid('magpie'), ...extra });
  const pzm = (pieces, files) => finishWith({ planned: ['magpie:v'], records: [mrec, ...checksOf(['magpie:v'])], results: files, manifestExtra: { ...noInput, pieces } });
  const pzGood = pzm(true, { 'magpie-v-pieces-p.json': mres({ variant: 'v+pieces', pieces: true }) });
  expect(pzGood?.summary?.publishable === true, `[red on 8cb2a92] PZ: a pieces run with Magpie's -pieces result is publishable (got ${JSON.stringify(pzGood?.summary?.codes ?? pzGood)})`);
  const pzOff = pzm(true, { 'magpie-v-pieces-p.json': mres({ variant: 'v+pieces', pieces: false }) });
  expect(pzOff?.steps?.[0]?.codes?.includes('PIECES_MISMATCH'), '[new API] PZ: a pieces plan with a store that has no pieces: PIECES_MISMATCH');
  const pzSneak = pzm(false, { 'magpie-v-p.json': mres({ pieces: true }) });
  expect(pzSneak?.steps?.[0]?.codes?.includes('PIECES_MISMATCH'), '[new API] PZ: a plan without pieces and a store with pieces: PIECES_MISMATCH');
  expect(pzm(false, { 'magpie-v-p.json': mres({}) })?.summary?.publishable === true, 'CONTROL PZ: a normal Magpie run is publishable');
  const untimedBusy = quiet({ untimed: true }, [{ ...ok, gate: { load: 11.9, free: 70, max_load: 12 } }]);
  expect(!codesF1(untimedBusy).includes('BUSY_AT_START') && codesF1(untimedBusy).includes('UNTIMED'), 'CONTROL F1: an untimed run is judged by UNTIMED alone (no per-step load code)');
}

// ---- Shell code, with a fake docker on PATH (no Docker is started). ----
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
const opt = n => { const i = args.indexOf(n); return i < 0 ? null : args[i + 1]; };
if (cmd === 'run') { // creates the container (writes its id into --cidfile like docker), then fails or not
  if (st.runFailsEarly) process.exit(125);
  const labels = {}; args.forEach((a, i) => { if (a === '--label') { const [k, v] = args[i + 1].split('='); labels[k] = v; } });
  const id = 'c' + String(st.containers.length + 1).padStart(63, '0');
  st.containers.push({ id, name: opt('--name') ?? id.slice(0, 12), running: true, labels }); save();
  if (opt('--cidfile')) fs.writeFileSync(opt('--cidfile'), id);
  if (st.runFails) process.exit(1);
  console.log(id); process.exit(0);
}
if (cmd === 'inspect') {
  const fi = args.findIndex(a => a === '--format' || a === '-f');
  const ref = args[args.length - 1], c = find(ref);
  if (st.fail?.inspect || !c || fi < 0) { console.error('Error: No such object: ' + ref); process.exit(1); }
  if (args[fi + 1] === '{{json .State}}') console.log(JSON.stringify({ Running: c.running, ExitCode: c.exitCode ?? 0, OOMKilled: !!c.oom, Error: '' }));
  else console.log(fmt(args[fi + 1], c));
  process.exit(0);
}
if (cmd === 'stop' || cmd === 'start') { // stop: the exit code of the server's own end (st.stopExit: 0 clean, 137 killed)
  const c = find(args[args.length - 1]);
  if (!c) process.exit(1);
  if (cmd === 'stop' && c.running) Object.assign(c, { running: false, exitCode: st.stopExit ?? 0 });
  if (cmd === 'start') c.running = true;
  save(); console.log(c.id); process.exit(0);
}
if (cmd === 'context') { console.log(st.endpoint ?? 'unix:///fake/docker.sock'); process.exit(0); }
if (cmd === 'info') { if (!st.daemonId) process.exit(1); console.log(st.daemonId); process.exit(0); }
if (cmd === 'ps') {
  if (st.fail?.ps) process.exit(1);
  const f = opt('--filter') ?? '';
  let cs = st.containers;
  if (f.startsWith('label=')) { const kv = f.slice(6), i = kv.indexOf('='); cs = cs.filter(c => c.labels[kv.slice(0, i)] === kv.slice(i + 1)); }
  if (f.startsWith('id=')) cs = cs.filter(c => c.id === f.slice(3));
  for (const c of cs) console.log(c.id);
  process.exit(0);
}
if (cmd === 'rm') {
  let rc = 0;
  for (const ref of args.slice(1).filter(a => !a.startsWith('-'))) {
    const c = find(ref);
    if (!c) { rc = 1; continue; }
    if (!st.rmKeeps) st.containers = st.containers.filter(x => x !== c);
  }
  save(); process.exit(rc);
}
if (cmd === 'logs') process.exit(0);
process.exit(1);
`, { mode: 0o755 });
const withDocker = (state, cmd, args, { env = {}, cwd } = {}) => {
  const sf = path.join(fakeDocker, 'state.json'), lf = path.join(fakeDocker, 'calls.ndjson');
  fs.writeFileSync(sf, JSON.stringify({ containers: [], ...state })); fs.writeFileSync(lf, '');
  const r = spawnSync(cmd, args, { cwd, encoding: 'utf8', timeout: 60_000, env: { ...process.env, PATH: `${fakeDocker}:${process.env.PATH}`, FAKE_DOCKER_STATE: sf, FAKE_DOCKER_LOG: lf, ...env } });
  return { status: r.status, stdout: r.stdout, state: JSON.parse(fs.readFileSync(sf, 'utf8')), calls: fs.readFileSync(lf, 'utf8').split('\n').filter(Boolean).map(l => JSON.parse(l)) };
};
const runRoots = (bench, h) => (fs.existsSync(path.join(bench, h, '.data')) ? fs.readdirSync(path.join(bench, h, '.data')).filter(n => n.startsWith('run-')) : []);

// RM1: Quickwit's EXIT trap: cleanup runs whatever the harness's status. The real run.sh (in a sandbox copy), a docker
// whose `run` makes the container and then fails (status 1).
{
  const sb = sandbox();
  const qw = path.join(sb.bench, 'quickwit', 'run.sh');
  const r = withDocker({ runFails: true }, 'bash', [qw, 'dev', 'default'], { env: { FAIR_RUN_ID: 'RM1TEST' } });
  expect(r.status !== 0 && r.state.containers.length === 0,
    `RM1: quickwit/run.sh that fails after docker made its container removes that container (status ${r.status}, left ${r.state.containers.length})`);
  expect(runRoots(sb.bench, 'quickwit').length === 0, 'RM1: the failed quickwit run leaves no run root behind');
  const ctl = withDocker({ runFailsEarly: true }, 'bash', [qw, 'dev', 'default'], { env: { FAIR_RUN_ID: 'RM1CTL' } });
  expect(ctl.status !== 0 && ctl.state.containers.length === 0, 'CONTROL RM1: a docker run that makes nothing leaves nothing and fails');
  sb.done('RM1');
  for (const code of [0, 1]) { // the trap with status 0 and 1, in the shared lane.sh
    const base = fs.mkdtempSync(path.join(os.tmpdir(), 'fair-trap-'));
    const t = withDocker({}, 'bash', ['-c', `set -euo pipefail; . "$1"; fair_root_start "$2"; docker run -d --cidfile "$(lane_cidfile)" x >/dev/null; exit ${code}`, '_', path.join(BENCH, 'lane.sh'), base]);
    expect(t.status === code && t.state.containers.length === 0 && fs.readdirSync(path.join(base, '.data')).length === 0,
      `RM1: fair_exit with status ${code}: the container removed by its cidfile id, the root removed, the status kept (got ${t.status}, ${t.state.containers.length} left)`);
    fs.rmSync(base, { recursive: true, force: true });
  }
  const base = fs.mkdtempSync(path.join(os.tmpdir(), 'fair-trap-'));
  const t = withDocker({ rmKeeps: true }, 'bash', ['-c', `set -euo pipefail; . "$1"; fair_root_start "$2"; docker run -d --cidfile "$(lane_cidfile)" x >/dev/null; exit 0`, '_', path.join(BENCH, 'lane.sh'), base]);
  expect(t.status === 97 && fs.readdirSync(path.join(base, '.data')).length === 1, 'RM1: a container that cannot be shown gone gives exit 97 and the root is kept (a container may still use it)');
  fs.rmSync(base, { recursive: true, force: true });
}

// TB3: the real shutdown outcome, through the shared shell path (bench/lane.sh fair_rest, then bench/fair-disk.mjs rest)
// with a fake docker: a clean stop; a server the stop had to kill (exit 137, as at the end of the 300 s); a server that
// had crashed (OOM-killed) before the stop; a docker inspect that fails. The gate decides on what `rest` recorded.
{
  const run = (state, container) => {
    const base = fs.mkdtempSync(path.join(os.tmpdir(), 'fair-tb3-'));
    const store = path.join(base, 'store');
    fs.mkdirSync(store);
    fs.writeFileSync(path.join(store, 'f'), 'x');
    fs.writeFileSync(`${store}.ingest.json`, JSON.stringify({ load_pid: deadPid(), rest: disk.restPlan({ roots: [store], published: { bytes: null, reason: 't' } }) }));
    const r = withDocker({ containers: [{ id: 'cidTB3', name: 'x', labels: {}, ...container }], ...state }, 'bash',
      ['-c', '. "$1"; FAIR_STORE=$2; fair_rest "$3" cidTB3', '_', path.join(BENCH, 'lane.sh'), store, path.join(BENCH, 'sqlite')], { env: { FAIR_DOCKER_ID: '' } });
    const snap = JSON.parse(fs.readFileSync(`${store}.ingest.json`, 'utf8')).snap;
    fs.rmSync(base, { recursive: true, force: true });
    const res = valid('clickhouse');
    res.runtime.container.id = 'cidTB3';
    if (snap) res.disk_inventory.snapshots[0].lifecycle = snap.lifecycle;
    return { status: r.status, calls: r.calls.map(c => c[0]), codes: snap ? codesOf(res, 'clickhouse') : null };
  };
  const clean = run({}, { running: true });
  expect(clean.status === 0 && clean.codes?.length === 0, `CONTROL TB3: a clean stop passes fair_rest and the gate (status ${clean.status}, codes ${clean.codes})`);
  const killed = run({ stopExit: 137 }, { running: true });
  expect(killed.status === 0 && killed.codes?.includes('UNCLEAN_SHUTDOWN'), `[red on 6d0b7a3] TB3: a server the stop had to kill (exit 137) is refused by the gate (codes ${killed.codes})`);
  const crashed = run({}, { running: false, exitCode: 137, oom: true });
  expect(crashed.codes?.includes('UNCLEAN_SHUTDOWN'), `[red on 6d0b7a3] TB3: a server that crashed (OOM) before the stop is refused by the gate (codes ${crashed.codes})`);
  const blind = run({ fail: { inspect: true } }, { running: true });
  expect(blind.status !== 0 && !blind.calls.includes('start'), `CONTROL TB3: a docker inspect that fails stops fair_rest before any restart (status ${blind.status})`);
}

// TM1: one Docker for the whole run. A step gets the frozen endpoint and daemon id (and the toolchain the runner built
// with); a cleanup on another daemon is not a cleanup; bench/run-fair.sh docker_freeze resolves the endpoint once.
{
  const env = step.cleanEnv({ PATH: '/bin', DOCKER_HOST: 'unix:///x.sock', DOCKER_CONTEXT: 'other', FAIR_DOCKER_ID: 'D1', CARGO_HOME: '/c', RUSTUP_HOME: '/r', RUSTUP_TOOLCHAIN: 'stable' });
  expect(env.DOCKER_HOST === 'unix:///x.sock' && env.FAIR_DOCKER_ID === 'D1', '[red on 6d0b7a3] TM1: a step gets the frozen Docker endpoint and the daemon id');
  expect(!('DOCKER_CONTEXT' in env), 'CONTROL TM1: DOCKER_CONTEXT never reaches a step (the runner resolves it into DOCKER_HOST)');
  expect(env.CARGO_HOME === '/c' && env.RUSTUP_HOME === '/r' && env.RUSTUP_TOOLCHAIN === 'stable', '[red on 6d0b7a3] TM1: a step gets the toolchain variables (CARGO_HOME, RUSTUP_HOME, RUSTUP_TOOLCHAIN)');
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'fair-tm1-'));
  fs.writeFileSync(path.join(root, 'cid.1'), 'cSTEP'); // the step's container, made on the run's daemon D1
  const rm = daemonId => withDocker({ daemonId }, 'bash', ['-c', '. "$1"; lane_rm "$2"', '_', path.join(BENCH, 'lane.sh'), root], { env: { FAIR_DOCKER_ID: 'D1' } }).status;
  expect(rm('D2') !== 0, '[red on 6d0b7a3] TM1: lane_rm on a daemon that is not the run\'s fails (an id that is not there proves nothing)');
  expect(rm('D1') === 0, 'CONTROL TM1: lane_rm on the run\'s daemon, the container gone: OK');
  fs.rmSync(root, { recursive: true, force: true });
  const fn = /^docker_freeze\(\) \{[\s\S]*?^\}$/m.exec(fs.readFileSync(path.join(BENCH, 'run-fair.sh'), 'utf8'))?.[0];
  expect(!!fn, '[new API] TM1: bench/run-fair.sh defines docker_freeze()');
  const freeze = (state, env) => withDocker(state, 'sh', ['-c', `${fn}\ndocker_freeze; echo "$DOCKER_HOST|\${DOCKER_CONTEXT:-}|$FAIR_DOCKER_ID"`], { env });
  expect(freeze({ daemonId: 'D1' }, { DOCKER_HOST: 'unix:///a', DOCKER_CONTEXT: 'b' }).status === 2, '[new API] TM1: DOCKER_HOST and DOCKER_CONTEXT both set: the run is refused');
  const f = freeze({ daemonId: 'D1', endpoint: 'unix:///frozen.sock' }, { DOCKER_HOST: '', DOCKER_CONTEXT: 'desktop' });
  expect(f.status === 0 && f.stdout.trim() === 'unix:///frozen.sock||D1', `[new API] TM1: the context is resolved once into DOCKER_HOST, DOCKER_CONTEXT unset, the daemon id kept (got ${f.stdout.trim()})`);
  expect(freeze({}, { DOCKER_HOST: '', DOCKER_CONTEXT: '' }).status === 2, '[new API] TM1: no daemon to name: the run is refused');
}

// TM2: the plan's versions come from the lane, never from the calling shell.
{
  const saved = process.env.POSTGRES_IMAGE;
  process.env.POSTGRES_IMAGE = 'postgres:17';
  // The pins carry a digest since 2026-12-04 (PIN below): compare the tag part.
  expect(manifest.plannedVersions('pinned').images.postgres?.split('@')[0] === 'postgres:18.7', '[new API] TM2: the pinned plan is the pin of postgres/run.sh, whatever the shell says');
  expect(manifest.plannedVersions('latest').images.postgres?.split('@')[0] === 'postgres:19.0', '[new API] TM2: the latest lane takes its image from bench/lanes/latest.env');
  if (saved === undefined) delete process.env.POSTGRES_IMAGE; else process.env.POSTGRES_IMAGE = saved;
}

// FM1: the planned LanceDB version is the lane's checked-in pin (its package.json), never the installed package: a stale
// install must not validate itself. A sandbox copy of bench/ with its own package.json and node_modules; the pins are
// the repo's (pinned 0.41.0, latest bench/lanes/latest 0.42.1), the installs are written by the test.
{
  const sb = sandbox(), tree = path.dirname(sb.bench), latest = path.join(sb.bench, 'lanes', 'latest');
  fs.unlinkSync(path.join(tree, 'node_modules'));
  fs.copyFileSync(path.join(BENCH, '..', 'package.json'), path.join(tree, 'package.json'));
  const pinOf = d => JSON.parse(fs.readFileSync(path.join(d, 'package.json'), 'utf8')).dependencies['@lancedb/lancedb'];
  const [pin, latestPin] = [pinOf(tree), pinOf(latest)];
  const install = (d, v) => {
    const m = path.join(d, 'node_modules', '@lancedb', 'lancedb');
    fs.mkdirSync(m, { recursive: true });
    fs.writeFileSync(path.join(m, 'package.json'), JSON.stringify({ name: '@lancedb/lancedb', version: v }));
  };
  const sm = await import(pathToFileURL(path.join(sb.bench, 'fair-manifest.mjs')).href);
  const refused = (lane, reported) => {
    const r = valid('lancedb');
    r.packages['@lancedb/lancedb'] = reported;
    return codesOf(r, 'lancedb', ctx({ versions: sm.plannedVersions(lane) })).includes('VERSION_NOT_PLANNED');
  };
  install(tree, latestPin); // a stale install under the pinned lane: the harness loads and reports it
  expect(refused('pinned', latestPin), `[red on 5e288ca] FM1: pinned lane pins ${pin}, ${latestPin} installed and reported: refused`);
  install(tree, pin);
  expect(!refused('pinned', pin), `CONTROL FM1: pinned lane, ${pin} installed and reported: accepted`);
  install(latest, pin);
  expect(refused('latest', pin), `[red on 5e288ca] FM1: latest lane pins ${latestPin}, ${pin} installed and reported: refused`);
  install(latest, latestPin);
  expect(!refused('latest', latestPin), `CONTROL FM1: latest lane, ${latestPin} installed and reported: accepted`);
  // A pin that is not one exact version (a range) plans no version: a plan with LanceDB is refused at begin.
  const pkg = JSON.parse(fs.readFileSync(path.join(tree, 'package.json'), 'utf8'));
  pkg.dependencies['@lancedb/lancedb'] = `^${pin}`;
  fs.writeFileSync(path.join(tree, 'package.json'), JSON.stringify(pkg));
  const data = path.join(tree, 'in');
  fs.mkdirSync(data);
  for (const f of ['spans.ndjson', 'truth.json', 'q4-ref.ndjson']) fs.writeFileSync(path.join(data, f), '{}\n');
  const lane = process.env.LANE;
  delete process.env.LANE;
  expect(throwsAny(() => sm.begin('p-fm1', path.join(tree, 'res'), ['lancedb:default'], { dataDir: data })), '[red on 5e288ca] FM1: a lane whose LanceDB pin is a range plans no version: begin refuses a plan with LanceDB');
  expect(!throwsAny(() => sm.begin('p-fm1', path.join(tree, 'res'), ['sqlite:fts5-os'], { dataDir: data })), 'CONTROL FM1: the same lane without LanceDB in the plan begins');
  if (lane !== undefined) process.env.LANE = lane;
  sb.done('FM1');
}

// RB1: a run never reuses, takes over or deletes a store that existed before it. The real sqlite/run.sh, run by hand in
// a sandbox copy of bench/, next to old-layout stores planted in THAT copy (TB1: mkdirSync without `recursive` refuses
// a path that is already there, before any write).
{
  const sb = sandbox();
  const data = path.join(sb.bench, 'sqlite', '.data');
  fs.mkdirSync(data);
  const plant = (name, owner) => {
    const st = path.join(data, name);
    fs.mkdirSync(st);
    fs.writeFileSync(path.join(st, 'sentinel'), 'kept by an earlier run');
    if (owner) fs.writeFileSync(`${st}.owner.json`, JSON.stringify(owner));
    return st;
  };
  const kept = plant('dev-fts5c0-os', { run_id: 'solo-OLD', pid: deadPid(), pid_start: 'gone' }); // a finished earlier hand run
  const ownerless = plant('dev-fts5-os', null);
  const res = fs.mkdtempSync(path.join(os.tmpdir(), 'fair-rb1-'));
  const run = v => spawnSync('bash', [path.join(sb.bench, 'sqlite', 'run.sh'), 'dev', v], { encoding: 'utf8', timeout: 120_000, env: { ...process.env, RESULTS: res, FAIR_RUN_ID: '' } });
  run('fts5c0-os');
  expect(fs.existsSync(path.join(kept, 'sentinel')), 'RB1: a hand run leaves the kept store of a finished earlier run alone (no takeover)');
  run('fts5-os');
  expect(fs.existsSync(path.join(ownerless, 'sentinel')), 'CONTROL RB1: a store with no owner record is left alone');
  expect(runRoots(sb.bench, 'sqlite').length === 0, 'RB1: each hand run deleted its own run root, and only it');
  fs.rmSync(res, { recursive: true, force: true });
  sb.done('RB1');
}

// A checkout under a symlinked folder (macOS: /var -> /private/var, where os.tmpdir() is): the run root's path and the
// harness's path differ only by the link, and the run root is still the harness's (found in a sandbox of the RB5 test).
{
  const base = fs.mkdtempSync(path.join(os.tmpdir(), 'fair-link-')), real = fs.realpathSync(base);
  fs.mkdirSync(path.join(real, 'h', '.data', 'run-x'), { recursive: true });
  const saved = { root: process.env.FAIR_RUN_ROOT, store: process.env.FAIR_STORE };
  process.env.FAIR_RUN_ROOT = path.join(base, 'h', '.data', 'run-x');
  process.env.FAIR_STORE = path.join(base, 'h', '.data', 'run-x', 'store');
  expect(!throwsAny(() => disk.variantPaths(path.join(real, 'h'))), `${base === real ? 'CONTROL (no link here)' : '[red on 6d0b7a3]'} variantPaths: a run root given through a symlinked path is the harness's`);
  process.env.FAIR_RUN_ROOT = path.join(real, 'other', '.data', 'run-x');
  expect(throwsAny(() => disk.variantPaths(path.join(real, 'h'))), 'CONTROL variantPaths: the run root of another harness is refused');
  for (const [k, v] of [['FAIR_RUN_ROOT', saved.root], ['FAIR_STORE', saved.store]]) if (v === undefined) delete process.env[k]; else process.env[k] = v;
  fs.rmSync(base, { recursive: true, force: true });
}

// RB2: a step sees only the allowed environment: a setting of the shell that started the run cannot reach a harness.
{
  const out = path.join(fs.mkdtempSync(path.join(os.tmpdir(), 'fair-env-')), 'out');
  const r = spawnSync(process.execPath, [path.join(import.meta.dirname, 'fair-step.mjs'), '--seconds', '30', '--out', out, '--',
    'sh', '-c', 'echo "mask=[${MAGPIE_MASK:-}] ch=[${CH_URL:-}] pieces=[${PIECES:-}] home=[${HOME:+set}] path=[${PATH:+set}]"'],
    { encoding: 'utf8', env: { ...process.env, MAGPIE_MASK: '/x/policy.json', CH_URL: 'http://elsewhere:8123', PIECES: '1' } });
  const text = fs.readFileSync(out, 'utf8');
  expect(r.status === 0 && /home=\[set\] path=\[set\]/.test(text), 'CONTROL RB2: PATH and HOME reach a step');
  expect(/mask=\[\] ch=\[\] pieces=\[\]/.test(text), `[red on 3d3475f] RB2: MAGPIE_MASK, CH_URL and PIECES of the starting shell do not reach a step (got ${text.trim()})`);
  fs.rmSync(path.dirname(out), { recursive: true, force: true });
}

// RB2: the ClickHouse harness sends no statement to an endpoint from the environment (CH_URL). A fake HTTP server stands
// for another session's ClickHouse; it records every request.
{
  const http = await import('node:http');
  const seen = [];
  const srv = http.createServer((req, res) => { let b = ''; req.on('data', d => (b += d)); req.on('end', () => { seen.push(decodeURIComponent(req.url) + ' ' + b); res.end(''); }); });
  await new Promise(r => srv.listen(0, '127.0.0.1', r));
  const port = srv.address().port;
  const sb = sandbox(); // TB1: the run root is made in a sandbox copy of bench/, never in this checkout
  const h = path.join(sb.bench, 'clickhouse');
  fs.mkdirSync(path.join(h, '.data'));
  const root = fs.mkdtempSync(path.join(h, '.data', 'run-'));
  const storeEnv = { FAIR_RUN_ROOT: root, FAIR_STORE: path.join(root, 'store') };
  const child = spawn(process.execPath, [path.join(h, 'bench.mjs'), 'ingest', 'dev', 'textindex-pos'], { stdio: 'ignore',
    env: { ...process.env, ...storeEnv, CH_URL: `http://127.0.0.1:${port}`, LANE_FILE: '' } });
  await Promise.race([new Promise(r => child.on('exit', r)), new Promise(r => setTimeout(r, 20_000))]);
  try { process.kill(child.pid, 'SIGKILL'); } catch {}
  srv.close();
  expect(!seen.some(q => /DROP|CREATE|INSERT/i.test(q)), `RB2: no DDL reaches an endpoint given by CH_URL (got ${seen.filter(q => /DROP|CREATE/i.test(q)).length} statements)`);
  sb.done('RB2 ClickHouse');
}

// TB2: L comes from the STOPPED store's own metadata, read by `rest`, never from a list made before the stop. The
// "retained A, published B" case: parts A (all_1_1_0, all_2_2_0) were active when the load read its catalog; a merge then
// published B (all_1_2_1) and kept A on disk (old_parts_lifetime). The chDB / ClickHouse plan names the table folder, and
// `rest` reads the active parts of the stopped store.
{
  const base = fs.mkdtempSync(path.join(os.tmpdir(), 'fair-tb2-'));
  const store = path.join(base, 'store'), table = path.join(store, 'store', 'abc', 'uuid');
  const file = (rel, bytes) => { fs.mkdirSync(path.dirname(path.join(table, rel)), { recursive: true }); fs.writeFileSync(path.join(table, rel), Buffer.alloc(bytes)); };
  file('all_1_1_0/data.bin', 60); file('all_2_2_0/data.bin', 40);
  const plan = { mergetree: [table], method: 'parts at rest' };
  file('all_1_2_1/data.bin', 210);
  const L = restOf(store, plan).published_file_bytes;
  expect(L.bytes === 210 && L.exact === true, `[red on 6d0b7a3] TB2: retained A, published B: L is B's files only (L ${L.bytes}, want 210)`);
  // [new API] the rule of MergeTreePartInfo::contains, and what loadDataParts skips
  file('all_3_3_0/data.bin', 5); file('tmp_merge_all_1_3_2/data.bin', 7); file('detached/all_4_4_0/data.bin', 9); file('format_version.txt', 1);
  const names = t => disk.activeParts(t).map(p => path.basename(p)).sort().join(' ');
  expect(names(table) === 'all_1_2_1 all_3_3_0', `[new API] TB2: active = not contained by another part; tmp*, detached and files skipped (got ${names(table)})`);
  const t2 = path.join(base, 't2');
  for (const n of ['all_1_2_1', 'all_1_2_1_7', 'all_0_5_2', 'all_0_4_2', 'p2_1_1_0']) fs.mkdirSync(path.join(t2, n), { recursive: true });
  expect(names(t2) === 'all_0_4_2 all_0_5_2 all_1_2_1_7 p2_1_1_0', `[new API] TB2: a mutation contains its source; equal level with other blocks does not; partitions apart (got ${names(t2)})`);
  // Quickwit: the Published splits of the stopped metastore.json; a split marked for deletion keeps its file.
  const qw = path.join(base, 'qw', 'indexes', 'spans');
  fs.mkdirSync(qw, { recursive: true });
  fs.writeFileSync(path.join(qw, 'metastore.json'), JSON.stringify({ version: '0.9', splits: [{ split_id: 'a', split_state: 'MarkedForDeletion' }, { split_id: 'b', split_state: 'Published' }, { split_id: 'c', split_state: 'Staged' }] }));
  for (const [id, n] of [['a', 100], ['b', 210], ['c', 5]]) fs.writeFileSync(path.join(qw, `${id}.split`), Buffer.alloc(n));
  const q = restOf(path.join(base, 'qw'), { quickwit: { metastore: path.join(qw, 'metastore.json'), split_dir: qw }, method: 'splits at rest' }).published_file_bytes;
  expect(q.bytes === 210, `[new API] TB2: Quickwit L = the Published splits of the stopped metastore.json (got ${q.bytes})`);
  fs.unlinkSync(path.join(qw, 'metastore.json'));
  const gone = restOf(path.join(base, 'qw'), { quickwit: { metastore: path.join(qw, 'metastore.json'), split_dir: qw }, method: 'splits at rest' }).published_file_bytes;
  expect(gone.bytes === null && !!gone.reason, '[new API] TB2: no metastore at rest: L is null with its reason');
  fs.rmSync(base, { recursive: true, force: true });
}

// RB5: one state for every engine: the real SQLite harness measures its store at rest (the connection closed, no -wal or
// -shm file), and records that the load process had exited.
{
  const sb = sandbox();
  const own = path.join(path.dirname(sb.bench), 'data');
  expect(!fs.lstatSync(own).isSymbolicLink() && fs.existsSync(path.join(own, 'dev', 'spans.ndjson')),
    '[red on bd2685c] RB5 gap: the sandbox has its own data/dev made by bench/gen.mjs, not a link to the checkout\'s data/ (a clean checkout has none)');
  const res = fs.mkdtempSync(path.join(os.tmpdir(), 'fair-rb5-'));
  const h = spawnSync('bash', [path.join(sb.bench, 'sqlite', 'run.sh'), 'dev', 'fts5-os'], { encoding: 'utf8', timeout: 120_000, env: { ...process.env, RESULTS: res, FAIR_RUN_ID: '' } });
  sb.done('RB5');
  const f = path.join(res, 'sqlite-fts5-os-dev.json');
  const r = fs.existsSync(f) ? JSON.parse(fs.readFileSync(f, 'utf8')) : null;
  const head = r?.disk_inventory?.snapshots?.[0];
  expect(h.status === 0 && !!r, `[red on bd2685c, clean checkout] RB5: the SQLite harness ran on the sandbox's dev data (exit ${h.status}${h.status ? `, ${(h.stderr ?? '').trim().split('\n').pop()}` : ''})`);
  expect(!!head && !head.folder_file_bytes.by_kind?.wal, `RB5: the SQLite headline is measured with the connection closed (wal kind: ${JSON.stringify(head?.folder_file_bytes.by_kind?.wal ?? null)})`);
  expect(head?.lifecycle?.load_process === 'exited', 'RB5: the headline records that the load process had exited');
  fs.rmSync(res, { recursive: true, force: true });
  { // `rest` refuses while the load runs or the container runs; a harness cannot write 'at-rest' itself
    const st = path.join(fs.mkdtempSync(path.join(os.tmpdir(), 'fair-rest-')), 'state.json');
    const store = fs.mkdtempSync(path.join(os.tmpdir(), 'fair-reststore-'));
    fs.writeFileSync(st, JSON.stringify({ load_pid: process.pid, rest: disk.restPlan({ roots: [store], published: { bytes: null, reason: 't' } }) }));
    expect(throwsAny(() => disk.rest(st)), '[new API] RB5: `rest` refuses while the load process still runs');
    fs.writeFileSync(st, JSON.stringify({ load_pid: deadPid(), rest: disk.restPlan({ roots: [store], published: { bytes: null, reason: 't' } }) }));
    const dk = running => args => (args[0] === 'inspect' ? JSON.stringify({ Running: running, ExitCode: 0, OOMKilled: false, Error: '' }) : '');
    expect(throwsAny(() => disk.rest(st, { container: 'cid', docker: dk(true) })), '[new API] RB5: `rest` refuses while the container still runs after its stop');
    expect((() => { try { return disk.rest(st, { container: 'cid', docker: dk(false) }).lifecycle?.server === 'stopped'; } catch { return false; } })(), '[new API] RB5: `rest` measures a stopped container and records it');
    expect(throwsAny(() => disk.snapshot({ phase: 'at-rest', roots: [store], published: { bytes: null, reason: 't' } })), '[new API] RB5: a harness cannot write an at-rest snapshot itself');
    fs.rmSync(path.dirname(st), { recursive: true, force: true });
    fs.rmSync(store, { recursive: true, force: true });
  }
}

// B6 (first round): a folder that changes while it is measured is never "complete" (CONTROL on both trees). The writer
// ends by itself after 20 s: a suite killed before its cleanup must not leave it writing (it once wrote 850,000 files).
{
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'fair-b6-'));
  fs.writeFileSync(path.join(root, 'wal.log'), 'x');
  fs.mkdirSync(path.join(root, 'seg'));
  const writer = spawn(process.execPath, ['-e', `const fs=require('fs');let i=0;setTimeout(()=>process.exit(0),20000);setInterval(()=>{fs.appendFileSync(${JSON.stringify(path.join(root, 'wal.log'))},'y'.repeat(100));fs.writeFileSync(${JSON.stringify(path.join(root, 'seg'))}+'/f'+(i++),'z')},1)`], { stdio: 'ignore' });
  for (let i = 0; i < 100 && !fs.existsSync(path.join(root, 'seg', 'f1')); i++) await new Promise(r => setTimeout(r, 50)); // the writer runs
  const busy = disk.snapshot({ phase: 'after-queries', roots: [root], published: { bytes: null, reason: 'test' } });
  process.kill(writer.pid, 'SIGKILL');
  expect(!busy.complete && busy.problems.includes('UNSTABLE'), `CONTROL B6: a folder written to during the inventory is incomplete (problems ${busy.problems})`);
  fs.rmSync(root, { recursive: true, force: true });
}

// M1, M2, M3 (first round, kept): Quickwit counters, ParadeDB's proxy L, the interrupted supervisor.
{
  const qm = await import('./quickwit/metrics.mjs');
  const line = (c, v) => `quickwit_cache_cache_hits_total{component_name="${c}"} ${v}`;
  expect(qm.cacheHits(200, `${line('partial_request', 0)}\n${line('predicate', 0)}\n`).hits === 0, 'CONTROL M1: both counters at 0 are 0 hits');
  expect(qm.cacheHits(200, `${line('partial_request', 0)}\n`).hits === 'unknown', 'CONTROL M1: a missing predicate counter is unknown');
  expect(qm.cacheHits(500, '').hits === 'unknown', 'CONTROL M1: a failed /metrics answer is unknown');
  const r = valid('quickwit'); r.caches_checked.cache_hits_after_queries = 'unknown';
  expect(codesOf(r, 'quickwit').includes('NO_CACHE_EVIDENCE'), 'CONTROL M1: the manifest refuses unknown Quickwit cache hits');
  const pg = await import('./postgres/disk.mjs');
  { // [new API] the ParadeDB plan marks L a proxy
    const store = fs.mkdtempSync(path.join(os.tmpdir(), 'fair-m2-'));
    fs.mkdirSync(path.join(store, '18', 'docker'), { recursive: true });
    fs.writeFileSync(path.join(store, '18', 'docker', 'PG_VERSION'), '18\n');
    const rows = async sql => (/data_directory/.test(sql) ? [{ data_directory: '/var/lib/postgresql/18/docker' }]
      : /spans_bm25/.test(sql) ? [{ b: 1000 }] : [{ total: 4000, tbl: 3000, idx: 1000, lc: 'off', ld: 'log' }]);
    const plan = await pg.paradedbPlan(rows, { store });
    expect(plan.published.exact === false && plan.published.bytes === 4000, '[new API] M2: ParadeDB\'s published size is a proxy');
    expect((await pg.pgPlan(rows, { store })).published.exact === true, '[new API] M2: plain Postgres keeps its exact L');
    fs.rmSync(store, { recursive: true, force: true });
  }
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'fair-m3-'));
  const sentinel = spawn('sleep', ['60'], { detached: true, stdio: 'ignore' });
  const sup = spawn(process.execPath, [path.join(import.meta.dirname, 'fair-step.mjs'), '--seconds', '120', '--grace-ms', '1000', '--out', path.join(tmp, 'out'),
    '--', 'sh', '-c', `trap "" INT TERM; echo $$ > ${tmp}/leader; sleep 120`], { stdio: 'ignore' });
  // The leader's pid once its line is complete: the file exists before the shell writes it, and a pid read as 0 would
  // be this process's own group (always "alive", and the cleanup below would kill it).
  const readLeader = () => { try { return Number(/^(\d+)\n$/.exec(fs.readFileSync(path.join(tmp, 'leader'), 'utf8'))?.[1] ?? 0); } catch { return 0; } };
  let leader = 0;
  for (let i = 0; i < 200 && !(leader = readLeader()); i++) await new Promise(r => setTimeout(r, 50));
  sup.kill('SIGTERM');
  const code = await Promise.race([new Promise(r => sup.on('exit', c => r(c))), new Promise(r => setTimeout(() => r('still running'), 15_000))]);
  const alive = pid => { try { process.kill(pid, 0); return true; } catch { return false; } };
  for (let i = 0; i < 40 && alive(leader); i++) await new Promise(r => setTimeout(r, 50)); // a killed leader is reaped by init a moment later
  expect(leader > 0 && code !== 'still running' && !alive(leader) && alive(sentinel.pid), `CONTROL M3: an interrupted step ends in the grace time, its stubborn leader gone (leader ${leader}, exit ${code})`);
  if (code === 'still running') { try { sup.kill('SIGKILL'); } catch {} if (leader > 0) try { process.kill(-leader, 'SIGKILL'); } catch {} }
  try { process.kill(sentinel.pid, 'SIGKILL'); } catch {}
  fs.rmSync(tmp, { recursive: true, force: true });
}

// QG (2026-12-04, Anurag: "the laptop must never hang"): no step starts an engine or a load while the 1-minute load is
// 12 or more or the free memory 40% or less (bench/fair-quiet.mjs). The real bench/run-fair.sh runs in a sandbox, with
// stubs first on PATH: sysctl and memory_pressure (the readings), pmset (AC), docker (off: the nodocker part), cargo
// and uv (the builds pass at once). The step is the real SQLite harness on the sandbox's dev data.
{
  const quiet = await import('./fair-quiet.mjs');
  expect(quiet.parseLoad('{ 40.36 22.38 19.76 }\n') === 40.36 && quiet.parseLoad('') === null, '[new API] QG: the 1-minute load of `sysctl -n vm.loadavg`');
  expect(quiet.parseFree('Pageouts: 1\n\nSystem-wide memory free percentage: 72%\n') === 72 && quiet.parseFree('x') === null, '[new API] QG: the free memory of `memory_pressure`');
  const lim = { maxLoad: 12, minFree: 40, pollMs: 0, maxWaitMs: 1000 };
  expect(quiet.isQuiet({ load: 11.9, free: 41 }, lim) && !quiet.isQuiet({ load: 12, free: 72 }, lim) && !quiet.isQuiet({ load: 1, free: 40 }, lim)
    && !quiet.isQuiet({ load: null, free: 72 }, lim) && !quiet.isQuiet({ load: 1, free: null }, lim), '[new API] QG: quiet = load < 12 and free > 40%; a value not read is not quiet');
  const seq = [{ load: 1, free: 30 }, { load: 1, free: 30 }, { load: 1, free: 70 }];
  let t = 0, i = 0;
  const lines = [];
  const w = await quiet.waitQuiet({ lim: { ...lim, pollMs: 30_000, maxWaitMs: 1_800_000 }, reader: () => seq[Math.min(i++, 2)], sleep: async ms => { t += ms; }, now: () => t, log: l => lines.push(l) });
  expect(w.quiet && w.checks === 3 && lines.filter(l => l.startsWith('waiting')).length === 2, `[new API] QG: low free memory alone makes the gate wait (checks ${w.checks})`);
  t = 0;
  const g = await quiet.waitQuiet({ lim: { ...lim, pollMs: 30_000, maxWaitMs: 1_800_000 }, reader: () => ({ load: 40, free: 70 }), sleep: async ms => { t += ms; }, now: () => t });
  expect(!g.quiet && g.waited_ms >= 1_800_000, '[new API] QG: the gate gives up after its max wait');

  // The real bench/run-fair.sh in a sandbox, with stub commands first on PATH. Default stubs: AC power, Docker off, the
  // builds pass, memory 72% free, and the load: the n-th reading of `sysctl -n vm.loadavg` is loads[n-1], the last one
  // again after the list. The runner reads it: 1 its "Load now" line, 2 the gate before the slot, 3 the step's start
  // line, 4 the gate inside the slot, then again for the next step.
  // results: (sandbox tree) => the RESULTS to give, or null to give none (default: a fresh temp folder).
  // harness: { name, body }: the sandbox's bench/<name>/run.sh replaced by a stub (it may write $RESULTS/seen.txt).
  const runFair = ({ loads = [1], part = 'nodocker', only = 'sqlite:fts5-os', stubs: extra = {}, env = {}, results, harness } = {}) => {
    const sb = sandbox();
    if (harness) fs.writeFileSync(path.join(sb.bench, harness.name, 'run.sh'), `#!/bin/sh\n${harness.body}\n`);
    // The runner asks for the installed packages (node_modules/@duckdb/node-api); the SQLite harness needs none of them,
    // so the sandbox gets an empty stand-in, and the test also runs before `pnpm install`.
    const nm = path.join(path.dirname(sb.bench), 'node_modules');
    fs.unlinkSync(nm);
    fs.mkdirSync(path.join(nm, '@duckdb', 'node-api'), { recursive: true });
    const stubs = fs.mkdtempSync(path.join(os.tmpdir(), 'fair-qg-stubs-'));
    const res = fs.mkdtempSync(path.join(os.tmpdir(), 'fair-qg-res-'));
    fs.writeFileSync(path.join(stubs, 'loads'), loads.join('\n') + '\n');
    const all = {
      sysctl: `if [ "$1 $2" = "-n vm.loadavg" ]; then echo x >> "${stubs}/load-reads"; n=$(wc -l < "${stubs}/load-reads")
  v=$(sed -n "\${n}p" "${stubs}/loads"); [ -n "$v" ] || v=$(tail -1 "${stubs}/loads"); echo "{ $v $v $v }"
else exec /usr/sbin/sysctl "$@"; fi`,
      memory_pressure: 'echo "System-wide memory free percentage: 72%"',
      pmset: 'echo "Now drawing from \'AC Power\'"',
      docker: 'exit 1', cargo: 'exit 0', uv: 'exit 0', ...extra,
      // a wrapper whose own shell puts another `node` first on PATH (as ~/.zshenv did under slot.sh)
      wrap: `PATH="${stubs}/shadow:$PATH"; export PATH; "$@"`,
    };
    fs.mkdirSync(path.join(stubs, 'shadow'));
    fs.writeFileSync(path.join(stubs, 'shadow', 'node'), `#!/bin/sh\necho "$*" >> "${stubs}/shadow-node.calls"\nexec "${process.execPath}" "$@"\n`);
    fs.chmodSync(path.join(stubs, 'shadow', 'node'), 0o755);
    for (const [n, body] of Object.entries(all)) { fs.writeFileSync(path.join(stubs, n), `#!/bin/sh\necho "$*" >> "${stubs}/${n}.calls"\n${body}\n`); fs.chmodSync(path.join(stubs, n), 0o755); }
    const tree = path.dirname(sb.bench);
    const given = results === undefined ? res : results(tree);
    // The shell that starts this suite may have run settings of its own: none of them reaches a sandbox run unless given.
    const inherited = { ...process.env };
    for (const k of ['FAIR_UNTIMED', 'FAIR_MAX_LOAD', 'FAIR_TIMED_MAX_LOAD', 'FAIR_MIN_FREE', 'KEEP_STORES', 'LANE', 'SERVER_MEM', 'SERVER_CPUS', 'STEP_SECONDS']) delete inherited[k];
    const runEnv = { ...inherited, PATH: `${stubs}:${process.env.PATH}`, RESULTS: given, ONLY: only, FAIR_QUIET_POLL: '0.2', FAIR_QUIET_MAX_WAIT: '60', FAIR_HEAVY_WRAP: '',
      ...(env.FAIR_HEAVY_WRAP === 'stub' ? { ...env, FAIR_HEAVY_WRAP: path.join(stubs, 'wrap') } : env) };
    if (given === null) delete runEnv.RESULTS;
    const r = spawnSync('sh', [path.join(sb.bench, 'run-fair.sh'), 'dev', part], { encoding: 'utf8', timeout: 180_000, env: runEnv });
    const inResults = fs.existsSync(path.join(tree, 'results')) && fs.readdirSync(path.join(tree, 'results'), { recursive: true }).some(f => String(f).endsWith(`${only.replace(':', '-')}-dev.json`));
    const log = fs.existsSync(path.join(res, 'run-dev.log')) ? fs.readFileSync(path.join(res, 'run-dev.log'), 'utf8') : '';
    const [h, v] = only.split(':');
    const ran = fs.existsSync(path.join(res, `${h}-${v}-dev.json`));
    const calls = n => (fs.existsSync(path.join(stubs, `${n}.calls`)) ? fs.readFileSync(path.join(stubs, `${n}.calls`), 'utf8') : '');
    const mf = path.join(res, `manifest-dev-${part}.json`);
    const manifestAfter = fs.existsSync(mf) ? JSON.parse(fs.readFileSync(mf, 'utf8')) : null;
    const seen = fs.existsSync(path.join(res, 'seen.txt')) ? fs.readFileSync(path.join(res, 'seen.txt'), 'utf8').trim() : null;
    const dockerCalls = calls('docker');
    const wrapped = calls('wrap');
    const shadowNode = calls('shadow-node');
    sb.done('QG');
    fs.rmSync(stubs, { recursive: true, force: true });
    fs.rmSync(res, { recursive: true, force: true });
    return { status: r.status, stderr: r.stderr, log, ran, inResults, seen, dockerCalls, wrapped, shadowNode, manifest: manifestAfter, start: log.indexOf(`=== ${only} | start`), waits: log.split('\n').filter(l => l.includes(`waiting before ${only}`)).length };
  };
  const ctl = runFair({ env: { FAIR_HEAVY_WRAP: 'stub' } });
  expect(ctl.ran && ctl.start >= 0, `CONTROL QG: a quiet machine: the step runs (exit ${ctl.status})`);
  expect(/fair-step\.mjs .*--step sqlite:fts5-os/.test(ctl.wrapped) && /(^| )cargo build --release -p magpie-bench$/m.test(ctl.wrapped),
    '[new API] FAIR_HEAVY_WRAP: each build and the step\'s supervisor run under the given command (a heavy-job slot), and the step still runs');
  expect(ctl.manifest?.steps?.[0]?.gate?.load === 1 && Object.keys(ctl.manifest?.summary?.codes ?? {}).includes('HEAVY_WRAP') && ctl.manifest?.summary?.publishable === false,
    `[red on 926e036] F1: the real runner writes the gate's reading into the step record (load ${ctl.manifest?.steps?.[0]?.gate?.load}) and a run under a wrapper is not publishable (codes ${JSON.stringify(ctl.manifest?.summary?.codes)})`);
  const timedHigh = runFair({ loads: [1, 1, 1, 3], env: { FAIR_QUIET_MAX_WAIT: '1' } });
  expect(!timedHigh.ran && /NOT QUIET before sqlite:fts5-os/.test(timedHigh.log),
    `[red on 926e036] F1: a timed run waits for a load under 2 (Rule 2), not 12: at a load of 3 the step never starts (result written ${timedHigh.ran})`);
  const untimedHigh = runFair({ loads: [3], env: { FAIR_UNTIMED: '1' } });
  expect(untimedHigh.ran, `CONTROL F1: an untimed check of answers still starts at a load of 3 (its limit is 12) (exit ${untimedHigh.status})`);
  expect(ctl.ran && ctl.shadowNode === '', `[red on 055a2be] FAIR_HEAVY_WRAP: a wrapper that changes PATH does not change the step's tools: the runner's node runs it (the other node ran ${ctl.shadowNode.split('\n').filter(Boolean).length} times)`);
  // Readings 1 to 3 busy: the "Load now" line and two checks of the first gate; then quiet.
  const busy = runFair({ loads: [40, 40, 40, 1] });
  expect(busy.waits >= 1 && busy.start > busy.log.lastIndexOf(`waiting before sqlite:fts5-os`) && busy.ran,
    `[red on bd2685c] QG: a load of 40 makes the runner wait before the step, then the step runs (waits ${busy.waits}, step started ${busy.start >= 0})`);
  const never = runFair({ loads: [40], env: { FAIR_QUIET_MAX_WAIT: '1' } });
  expect(never.status !== 0 && never.start === -1 && !never.ran && /NOT QUIET before sqlite:fts5-os/.test(never.log),
    `[red on bd2685c] QG: a machine that stays busy past the max wait: the run stops before the step, no engine started (exit ${never.status}, step started ${never.start >= 0})`);

  // QG2: quiet at the first check, busy inside the heavy-job slot (a slot came free minutes later, under another load):
  // the gate inside the slot waits, gives up, and the step never starts.
  const late = runFair({ loads: [1, 1, 1, 40], env: { FAIR_QUIET_MAX_WAIT: '1', FAIR_HEAVY_WRAP: 'stub' } });
  expect(late.status !== 0 && !late.ran && /NOT QUIET before sqlite:fts5-os/.test(late.log) && /sqlite:fts5-os did not start/.test(late.log),
    `[red on a0fe871] QG2: a load of 40 read again inside the slot, just before the step: the step never starts and the run stops (exit ${late.status}, result written ${late.ran})`);

  // UT (2026-12-05): the in-process part refuses a running Docker (its VM takes RAM and CPU), unless FAIR_UNTIMED=1: an
  // untimed check of answers, which the manifest records and never calls publishable (code UNTIMED).
  const dockerUp = 'case "$1" in info|version) echo up; exit 0 ;; *) exit 1 ;; esac';
  const refused = runFair({ stubs: { docker: dockerUp } });
  expect(refused.status === 2 && !refused.ran, `CONTROL UT: Docker on: the in-process part is refused (exit ${refused.status})`);
  const untimed = runFair({ stubs: { docker: dockerUp }, env: { FAIR_UNTIMED: '1' } });
  expect(untimed.ran && untimed.manifest?.untimed === true && untimed.manifest?.summary?.publishable === false && 'UNTIMED' in (untimed.manifest?.summary?.codes ?? {}),
    `[new API] UT: FAIR_UNTIMED=1 with Docker on: the step runs, and the manifest says untimed and NOT publishable (codes ${JSON.stringify(untimed.manifest?.summary?.codes ?? null)})`);
  expect(ctl.manifest?.untimed === false && !('UNTIMED' in (ctl.manifest?.summary?.codes ?? {})), 'CONTROL UT: a run without the flag is not marked untimed');

  // LX (2026-12-05): on Linux Docker is a service that holds nothing while no container runs. The in-process part runs
  // with it on when no container runs, and refuses a running container or a `docker ps` that fails (a stub uname says Linux).
  const dockerUpPs = ps => `case "$1" in info|version) echo up ;; ps) ${ps === 'fail' ? 'exit 1' : `printf '%s' '${ps}'`} ;; *) exit 1 ;; esac`;
  const linIdle = runFair({ stubs: { uname: 'echo Linux', docker: dockerUpPs('') } });
  expect(linIdle.ran && /Docker runs natively \(Linux\) with no container/.test(linIdle.log), `[new API] LX: Linux, Docker on with no container: the in-process part runs (exit ${linIdle.status})`);
  const linBusy = runFair({ stubs: { uname: 'echo Linux', docker: dockerUpPs('abc123def456') } });
  expect(linBusy.status === 2 && !linBusy.ran && /container\(s\) run: the in-process engines need the machine/.test(linBusy.stderr), `LX: Linux, a container runs: the in-process part is refused (exit ${linBusy.status})`);
  const linBlind = runFair({ stubs: { uname: 'echo Linux', docker: dockerUpPs('fail') } });
  expect(linBlind.status === 2 && !linBlind.ran, `LX: Linux, docker ps fails: refused (fail closed) (exit ${linBlind.status})`);

  // PZ (2026-12-05): FAIR_PIECES=1 reaches the Magpie steps only (pieces on, not the default); PIECES of the starting shell
  // reaches no step. A stub Magpie harness writes what it sees.
  const stubMagpie = { name: 'magpie', body: 'echo "FAIR_PIECES=[${FAIR_PIECES:-}] PIECES=[${PIECES:-}]" > "$RESULTS/seen.txt"; exit 1' };
  const pzOn = runFair({ only: 'magpie:zstd9-b1048576', harness: stubMagpie, env: { FAIR_PIECES: '1' } });
  expect(pzOn.seen === 'FAIR_PIECES=[1] PIECES=[]' && pzOn.manifest?.pieces === true, `[red on 8cb2a92] PZ: FAIR_PIECES=1 reaches the Magpie step, and the manifest says pieces (saw ${pzOn.seen}, manifest pieces ${pzOn.manifest?.pieces})`);
  const pzShell = runFair({ only: 'magpie:zstd9-b1048576', harness: stubMagpie, env: { PIECES: '1' } });
  expect(pzShell.seen === 'FAIR_PIECES=[0] PIECES=[]' && pzShell.manifest?.pieces === false, `CONTROL PZ: PIECES of the starting shell reaches no step; the plan is pieces off (saw ${pzShell.seen})`);
  const pzOther = runFair({ only: 'sqlite:fts5-os', harness: { name: 'sqlite', body: stubMagpie.body }, env: { FAIR_PIECES: '1' } });
  expect(pzOther.seen === 'FAIR_PIECES=[0] PIECES=[]', `[new API] PZ: no other harness gets FAIR_PIECES=1 (sqlite saw ${pzOther.seen})`);

  // F3 (review of 926e036): an untimed run never writes into results/: there its files would replace timed ones of the
  // same name, and bench/report.mjs reads no manifest. FAIR_UNTIMED=1 without RESULTS, or with RESULTS under results/
  // (also through ..), is refused before any step; a RESULTS outside results/ runs (CONTROL: UT above).
  const unRes = runFair({ env: { FAIR_UNTIMED: '1' }, results: () => null });
  expect(unRes.status === 2 && !unRes.inResults && /FAIR_UNTIMED=1 needs RESULTS/.test(unRes.stderr),
    `[red on 926e036] F3: FAIR_UNTIMED=1 with no RESULTS is refused, nothing written into results/ (exit ${unRes.status}, a result in results/: ${unRes.inResults})`);
  const inRes = runFair({ env: { FAIR_UNTIMED: '1' }, results: tree => path.join(tree, 'bench', '..', 'results', 'fair-untimed') });
  expect(inRes.status === 2 && !inRes.inResults && /is under results\//.test(inRes.stderr),
    `[red on 926e036] F3: FAIR_UNTIMED=1 with RESULTS under results/ (through ..) is refused (exit ${inRes.status}, a result in results/: ${inRes.inResults})`);

  // IMG (2026-12-04): a step never pulls. Every image of the plan must be on the run's Docker before the first step; a
  // pull hung on Docker's credential helper that day. A stub Docker: up, one daemon, a VM large enough for the lane, and
  // `image inspect` as given; every other call fails (a step that starts fails at its `docker run`).
  const fakeDockerUp = (inspect, ps = '') => `case "$1 $2" in
  "context inspect") echo "unix:///nonexistent/fair-test.sock" ;;
  "info -f") case "$3" in *NCPU*) echo "10 17179869184" ;; *) echo FAIR-TEST-DAEMON ;; esac ;;
  "image inspect") exit ${inspect} ;;
  "ps -q") ${ps === 'fail' ? 'exit 1' : `printf '%s' '${ps}'`} ;;
  *) exit 1 ;;
esac`;
  // F1 (review of 926e036): a timed docker part needs Docker to itself: another container running, or a `docker ps` that
  // fails, stops it before the first step; an untimed check of answers may share Docker.
  const busyDocker = runFair({ part: 'docker', only: 'clickhouse:textindex-pos', stubs: { docker: fakeDockerUp(0, 'abc123def456') } });
  expect(busyDocker.status === 2 && busyDocker.start === -1 && !/^run /m.test(busyDocker.dockerCalls) && /other container\(s\) run on this Docker/.test(busyDocker.stderr),
    `[red on 926e036] F1: another container on Docker stops a timed docker part before its first step (exit ${busyDocker.status}, step started ${busyDocker.start >= 0})`);
  const psFails = runFair({ part: 'docker', only: 'clickhouse:textindex-pos', stubs: { docker: fakeDockerUp(0, 'fail') } });
  expect(psFails.status === 2 && psFails.start === -1, `[red on 926e036] F1: a docker ps that fails stops a timed docker part (exit ${psFails.status})`);
  const sharedUntimed = runFair({ part: 'docker', only: 'clickhouse:textindex-pos', stubs: { docker: fakeDockerUp(0, 'abc123def456') }, env: { FAIR_UNTIMED: '1' } });
  expect(sharedUntimed.start >= 0, `CONTROL F1: an untimed docker part may share Docker (step started ${sharedUntimed.start >= 0})`);
  const noImg = runFair({ part: 'docker', only: 'clickhouse:textindex-pos', stubs: { docker: fakeDockerUp(1) } });
  expect(noImg.status === 2 && noImg.start === -1 && !/^run /m.test(noImg.dockerCalls) && /clickhouse\/clickhouse-server:[^ ]* is not on this Docker/.test(noImg.stderr),
    `[red on bd2685c] IMG: an image of the plan that is not on Docker stops the run before the first step, nothing pulled or run (exit ${noImg.status}, step started ${noImg.start >= 0})`);
  const img = runFair({ part: 'docker', only: 'clickhouse:textindex-pos', stubs: { docker: fakeDockerUp(0) } });
  expect(img.start >= 0 && /^image inspect clickhouse\/clickhouse-server:/m.test(img.dockerCalls), `CONTROL IMG: with the image there, the step starts (step started ${img.start >= 0})`);
}

// LX (2026-12-05): the race runs on Linux too (one EC2 machine). bench/fair-host.mjs reads the machine on both systems,
// fail closed; the result notes say what is true where the run was (no macOS storage path on Linux).
{
  const H = await import('./fair-host.mjs');
  expect(JSON.stringify(H.parseLoads('{ 40.36 22.38 19.76 }\n')) === '[40.36,22.38,19.76]' && JSON.stringify(H.parseLoads('0.52 0.40 0.31 2/345 6789\n')) === '[0.52,0.4,0.31]'
    && H.parseLoads('') === null, '[new API] LX: the loads of macOS sysctl and of Linux /proc/loadavg');
  expect(H.parseMeminfo('MemTotal:       65000000 kB\nMemFree:  1000 kB\nMemAvailable:   48750000 kB\n') === 75 && H.parseMeminfo('MemTotal: 10 kB\n') === null,
    '[new API] LX: the free memory of Linux /proc/meminfo is MemAvailable / MemTotal; without MemAvailable it is not read');
  const fake = fs.mkdtempSync(path.join(os.tmpdir(), 'fair-lx-'));
  const sys = path.join(fake, 'sys'), proc = path.join(fake, 'proc');
  fs.mkdirSync(path.join(sys, 'class', 'power_supply'), { recursive: true });
  fs.mkdirSync(proc);
  fs.writeFileSync(path.join(proc, 'loadavg'), '1.50 1.20 0.90 3/400 1234\n');
  fs.writeFileSync(path.join(proc, 'meminfo'), 'MemTotal: 1000 kB\nMemAvailable: 600 kB\n');
  const lin = { platform: 'linux', sys, proc };
  expect(H.power(lin).ok === true, `[new API] LX: a Linux machine with no power supply (a server, a cloud machine) passes the power check (${H.power(lin).why})`);
  fs.mkdirSync(path.join(sys, 'class', 'power_supply', 'AC'));
  fs.writeFileSync(path.join(sys, 'class', 'power_supply', 'AC', 'type'), 'Mains\n');
  expect(H.power(lin).ok === true, 'CONTROL LX: a mains supply alone is no battery');
  fs.mkdirSync(path.join(sys, 'class', 'power_supply', 'BAT0'));
  fs.writeFileSync(path.join(sys, 'class', 'power_supply', 'BAT0', 'type'), 'Battery\n');
  expect(H.power(lin).ok === false, '[new API] LX: a Linux machine with a battery (a laptop) is refused');
  expect(H.power({ platform: 'linux', sys: path.join(fake, 'nosys'), proc }).ok === false, '[new API] LX: no /sys/class/power_supply to read: refused (fail closed)');
  expect(H.power({ platform: 'win32' }).ok === false, '[new API] LX: an unknown platform is refused');
  const quiet = await import('./fair-quiet.mjs');
  const r = quiet.read(lin);
  expect(r.load === 1.5 && r.free === 60, `[new API] LX: the gate reads Linux /proc (load ${r.load}, free ${r.free})`);
  expect(quiet.read({ platform: 'linux', sys, proc: path.join(fake, 'noproc') }).load === null, 'LX: no /proc/loadavg: no reading, so the gate says busy (fail closed)');
  fs.rmSync(fake, { recursive: true, force: true });
  const mac = fair.dockerSyncNote('darwin'), lnx = fair.dockerSyncNote('linux');
  expect(/Docker Desktop/.test(mac) && /F_FULLFSYNC/.test(mac) && !/macOS|Docker Desktop|virtiofs/.test(lnx) && /natively/.test(lnx) && fair.hostWord('linux') === 'the Linux host',
    '[new API] LX: the storage note of a Docker engine says what is true on each system');
  // No harness note names the macOS storage path by itself any more: they all take it from bench/fair.mjs.
  const hard = ['elasticsearch/run.mjs', 'greptimedb/run.mjs', 'postgres/run.mjs', 'paradedb/run.mjs', 'doris/run.mjs', 'openobserve/run.mjs', 'quickwit/query.mjs', 'clickhouse/bench.mjs']
    .filter(f => /Docker Desktop|on the macOS host|reaches the Mac disk/.test(fs.readFileSync(path.join(import.meta.dirname, f), 'utf8')));
  expect(hard.length === 0, `[red on bca6344] LX: no server harness writes the macOS storage path into its notes by itself (still: ${hard.join(', ') || 'none'})`);
}

// SUM (2026-12-05): bench/fair-summary.mjs, the tables of a race. p99 of 7 warm runs is the slowest (nearest rank); a rival
// counts only with every check of its manifest step passed; L only where it is exact; a query that is not ok shows its status.
{
  const S = await import('./fair-summary.mjs');
  expect(S.p99([1, 2, 3, 4, 5, 6, 70]) === 70 && S.median([5, 1, 3]) === 3 && S.median([1, 2, 3, 4]) === 2.5, '[new API] SUM: p50 is the median, p99 of 7 runs the slowest');
  const rows = [{ eng: 'magpie', name: 'magpie/x', codes: 'OK', v: 5 }, { eng: 'a', name: 'a/x', codes: 'OK', v: 7 },
    { eng: 'b', name: 'b/x', codes: 'UNCLEAN_SHUTDOWN', v: 1 }, { eng: 'c', name: 'c/x', codes: 'OK', v: 3, inexact: true }];
  const best = S.bestRival(rows, r => r.v);
  expect(best?.[0] === 'c/x' && S.bestRival(rows, r => r.v, r => !r.inexact)?.[0] === 'a/x' && S.bestRival([rows[0], rows[2]], r => r.v) === null,
    `[new API] SUM: the best rival skips Magpie and a step that failed a check, and a filter (an inexact L) (got ${JSON.stringify(best)})`);
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'fair-sum-'));
  const d = path.join(root, 'fair', 'M');
  fs.mkdirSync(d, { recursive: true });
  const res = (eng, v, load, q2warm, q3status = 'ok') => ({ engine: eng, variant: v, profile: 'dev', ingest_seconds: load,
    disk_inventory: { snapshots: [{ folder_file_bytes: { bytes: 2e6 }, folder_allocated_bytes: { bytes: 3e6 }, published_file_bytes: { bytes: 1e6, exact: true } }] },
    queries: Object.fromEntries(['Q1', 'Q2', 'Q3', 'Q4', 'Q5', 'Q6', 'Q7', 'Q8'].map(id => [id, id === 'Q3' && q3status !== 'ok' ? { status: q3status, ok: false }
      : { status: 'ok', ok: true, cold_ms: 9, warm_ms: id === 'Q2' ? q2warm : [1, 1, 1, 1, 1, 1, 1] }])) });
  fs.writeFileSync(path.join(d, 'magpie-zstd9-b1048576-dev.json'), JSON.stringify(res('magpie', 'zstd9-b1048576', 10, [1, 1, 1, 2, 2, 2, 9])));
  fs.writeFileSync(path.join(d, 'sqlite-fts5-disk-dev.json'), JSON.stringify(res('sqlite', 'fts5-disk', 4, [3, 3, 3, 3, 3, 3, 3], 'fail')));
  fs.writeFileSync(path.join(d, 'manifest-dev-nodocker.json'), JSON.stringify({ profile: 'dev', lane: 'pinned', planned: ['magpie:zstd9-b1048576', 'sqlite:fts5-disk'],
    steps: [{ step: 'magpie:zstd9-b1048576', codes: [] }, { step: 'sqlite:fts5-disk', codes: ['QUERY_Q3_FAIL'] }] }));
  const t = S.summary(root, 'M');
  expect(/\| magpie\/zstd9-b1048576 \| OK \| 10\.0 \| 2\.0 \| 3\.0 \| 1\.0 \|/.test(t) && /\| 2\.0 \/ 9\.0 \|/.test(t) && /\| sqlite\/fts5-disk \| QUERY_Q3_FAIL \|.*\| FAIL \|/.test(t),
    '[new API] SUM: the table row: load, W, A, L in MB, Q2 p50 / p99, the manifest code, a failed query as FAIL');
  expect(/- load: -/.test(t), '[new API] SUM: a rival whose step failed a check is no best rival (load: no rival left)');
  fs.rmSync(root, { recursive: true, force: true });
}

// F2 (review of 926e036): the Quickwit wait after each start (bench/quickwit/wait.mjs) must see an empty searcher pool. A
// fake Quickwit answers the count of all spans at once (Quickwit answers it from split metadata, without the pool) and
// fails the count with a start time after all data (it assigns jobs) with "no available searcher nodes" for the first 3
// tries. The wait returns only after the pool answered, through its CLI as bench/quickwit/run.sh calls it.
{
  const { AFTER_ALL_DATA } = await import('./quickwit/wait.mjs');
  const http = await import('node:http');
  const fake = poolFailures => {
    const seen = { count: 0, pool: 0 };
    const srv = http.createServer((req, res) => {
      let b = '';
      req.on('data', d => (b += d));
      req.on('end', () => {
        const body = JSON.parse(b || '{}');
        if (body.start_timestamp === AFTER_ALL_DATA) {
          if (seen.pool++ < poolFailures) { res.statusCode = 500; res.end(JSON.stringify({ message: 'internal error: `failed to assign search jobs: there are no available searcher nodes in the cluster`' })); }
          else res.end(JSON.stringify({ num_hits: 0, hits: [] }));
        } else { seen.count++; res.end(JSON.stringify({ num_hits: 7, hits: [] })); }
      });
    });
    return new Promise(r => srv.listen(0, '127.0.0.1', () => r({ srv, seen, base: `http://127.0.0.1:${srv.address().port}` })));
  };
  const cli = (base, want, timeout) => new Promise(r => {
    const c = spawn(process.execPath, [path.join(import.meta.dirname, 'quickwit', 'wait.mjs'), base, String(want), String(timeout)], { stdio: 'ignore' });
    c.on('exit', code => r(code));
  });
  const a = await fake(3);
  const code = await cli(a.base, 7, 20);
  a.srv.close();
  expect(code === 0 && a.seen.pool === 4, `[new API, planted: red without step 2] F2: the Quickwit wait returns only after the searcher pool answered (exit ${code}, pool tries ${a.seen.pool}, want 4)`);
  const b = await fake(1e9);
  const never = await cli(b.base, 7, 1);
  b.srv.close();
  expect(never === 1 && b.seen.count >= 1, `[new API] F2: a pool that never answers: the wait fails after its time (exit ${never})`);
  const c = await fake(0);
  const wrong = await cli(c.base, 8, 1);
  c.srv.close();
  expect(wrong === 1 && c.seen.pool === 0, `CONTROL F2: a count that is not the truth's: the wait fails at step 1 (exit ${wrong}, pool tries ${c.seen.pool})`);
  const qw = fs.readFileSync(path.join(import.meta.dirname, 'quickwit', 'run.sh'), 'utf8');
  expect(/fair_rest "\$DIR" "\$CID"\nwait_ready\nwait_searchable/.test(qw) && /wait_searchable\(\) \{ node "\$DIR\/wait\.mjs"/.test(qw),
    'F2: bench/quickwit/run.sh runs the wait (wait.mjs) after the restart of the at-rest step');
}

// GW (2026-12-05): the legacy size walk of a RUNNING server's folder (fair.pathBytes; GreptimeDB uses it now) must not
// crash when the server deletes files during the walk: GreptimeDB's own walk stopped its dev step with ENOENT. Another
// process deletes and makes again 40 folders of 10 files in a loop (it ends by itself after 6 s; lessons: a test's
// helper never outlives it) while the test walks for 3 s. Measured on 2026-12-05: the old helper crashed after 40 walks,
// GreptimeDB's walk after 5.
{
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'fair-gw-'));
  for (let d = 0; d < 40; d++) { fs.mkdirSync(path.join(root, `d${d}`)); for (let i = 0; i < 10; i++) fs.writeFileSync(path.join(root, `d${d}`, `f${i}`), 'x'); }
  const churn = spawn(process.execPath, ['-e', `const fs=require('fs'),p=require('path');const end=Date.now()+6000;while(Date.now()<end){for(let d=0;d<40;d++){const D=p.join(${JSON.stringify(root)},'d'+d);fs.rmSync(D,{recursive:true,force:true});fs.mkdirSync(D);for(let i=0;i<10;i++)fs.writeFileSync(p.join(D,'f'+i),'x')}}`], { stdio: 'ignore' });
  await new Promise(r => setTimeout(r, 300));
  let walks = 0, err = null;
  for (const t0 = Date.now(); Date.now() - t0 < 3000; walks++) { try { fair.pathBytes(root); } catch (e) { err = e.code ?? String(e); break; } }
  try { churn.kill('SIGKILL'); } catch {}
  expect(err === null && walks > 20, `[red on 73deaea] GW: the legacy walk of a folder whose files are deleted during it does not crash (${walks} walks, ${err ? `error ${err}` : 'no error'})`);
  fs.rmSync(root, { recursive: true, force: true });
}

// M4 (first round): begin refuses to start when an input the plan reads is not there yet.
{
  const d = fs.mkdtempSync(path.join(os.tmpdir(), 'fair-inputs-'));
  const data = path.join(d, 'data'); fs.mkdirSync(data);
  for (const f of ['spans.ndjson', 'truth.json', 'q4-ref.ndjson']) fs.writeFileSync(path.join(data, f), '{}\n');
  expect(throwsAny(() => manifest.begin('p-test', path.join(d, 'res'), ['magpie:zstd9-b1048576'], { dataDir: data })), 'CONTROL M4: begin with a Magpie step and no extra inputs is refused');
  fs.rmSync(d, { recursive: true, force: true });
}
fs.rmSync(fakeDocker, { recursive: true, force: true });

fs.rmSync(dir, { recursive: true, force: true });
const realAfter = new Set(realData());
const lost = realBefore.filter(e => !realAfter.has(e));
expect(lost.length === 0, `[red on 6d0b7a3's own suite] TB1: the suite deleted nothing of this checkout: every entry of bench/*/.data from before it is still there (gone: ${lost.length ? lost.map(e => path.relative(BENCH, e.split('@')[0])).join(', ') : 'none'})`);
console.log(failed ? `${failed} FAILED` : 'all passed');
process.exitCode = failed ? 1 : 0;
