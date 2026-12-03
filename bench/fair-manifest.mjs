// The manifest of one run of bench/run-fair.sh (ANU-70): what a reader needs to trust or refuse the result files of the
// run. Hashes and counts only: never a text of a data set (bench/AGENTS.md "Real data sets").
//   node bench/fair-manifest.mjs begin  <profile> <results dir> <planned step>...   (before the first step)
//   node bench/fair-manifest.mjs finish <profile> <results dir>                      (after the last step; exit 1 = not publishable)
// begin:  run id, git commit, host, power, tools, the server lane, the input files (sha256, bytes, lines), the sha256
//         of every config and harness file of bench/ and of the lock files, and the planned steps.
// finish: reads the step records of bench/fair-step.mjs ($RESULTS/steps-<profile>-<part>.ndjson) and each step's result file,
//         and checks, fail-closed: every planned step ran and exited 0; its result file is there; Q1..Q8 each have a status
//         'ok', or 'unsupported' only where ALLOWED_UNSUPPORTED says so; the disk contract (bench/fair-disk.mjs) is
//         complete; durability and caches_checked are there; the input files did not change; and, for a real data set
//         or PRIVATE=1, no needle of the truth is in a result file. Every failure is a fixed code.
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { createHash } from 'node:crypto';
import { execFileSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { DISK_CONTRACT } from './fair-disk.mjs';

const ROOT = path.resolve(import.meta.dirname, '..');
export const QUERY_IDS = ['Q1', 'Q2', 'Q3', 'Q4', 'Q5', 'Q6', 'Q7', 'Q8'];
// A query a harness declares unsupported on purpose (bench/AGENTS.md): only these. Any other 'unsupported' is a FAIL.
export const ALLOWED_UNSUPPORTED = { lancedb: ['Q6'] };
const INPUTS = ['spans.ndjson', 'truth.json', 'q4-ref.ndjson', 'extra.ndjson', 'truth-extra.json'];
// The files a run reads besides the data: shared code, harnesses, configs, locks. Folders of stores, builds and
// virtual environments are skipped.
const SKIP = new Set(['.data', 'index', 'target', '.venv', 'node_modules', '__pycache__']);
const HARNESSES = ['magpie/run.sh', 'magpie/Cargo.toml', 'magpie/src/main.rs', 'sqlite', 'duckdb', 'tantivy', 'lancedb', 'chdb', 'clickhouse', 'quickwit',
  'greptimedb', 'postgres', 'paradedb', 'elasticsearch', 'doris', 'openobserve', 'lanes'];
const SHARED = ['bench/fair.mjs', 'bench/fair.py', 'bench/fair-disk.mjs', 'bench/fair-step.mjs', 'bench/fair-manifest.mjs', 'bench/lane.sh',
  'bench/run-fair.sh', 'bench/q4-ref.mjs', 'bench/report.mjs', 'package.json', 'pnpm-lock.yaml', 'Cargo.lock'];

const sha256File = f => {
  const h = createHash('sha256');
  const fd = fs.openSync(f, 'r');
  const buf = Buffer.allocUnsafe(8 << 20);
  let n, lines = 0;
  while ((n = fs.readSync(fd, buf, 0, buf.length, null)) > 0) {
    const chunk = buf.subarray(0, n);
    h.update(chunk);
    for (let p = chunk.indexOf(10); p !== -1; p = chunk.indexOf(10, p + 1)) lines++;
  }
  fs.closeSync(fd);
  return { sha256: h.digest('hex'), lines };
};
const filesOf = p => {
  const abs = path.join(ROOT, p);
  if (!fs.existsSync(abs)) return [];
  if (fs.statSync(abs).isFile()) return [p];
  return fs.readdirSync(abs, { withFileTypes: true }).filter(e => !SKIP.has(e.name) && !e.name.startsWith('.data'))
    .flatMap(e => (e.isDirectory() ? filesOf(path.join(p, e.name)) : e.isFile() && !e.name.endsWith('.ingest.json') && !e.name.endsWith('.lane.json') ? [path.join(p, e.name)] : []));
};
const tryRun = (cmd, args) => { try { return execFileSync(cmd, args, { encoding: 'utf8', stdio: ['ignore', 'pipe', 'ignore'] }).trim(); } catch { return null; } };
// One manifest and one steps file per profile and part of bench/run-fair.sh (FAIR_PART: all, nodocker, docker).
const tag = profile => `${profile}${process.env.FAIR_PART ? `-${process.env.FAIR_PART}` : ''}`;
const manifestFile = (dir, profile) => path.join(dir, `manifest-${tag(profile)}.json`);
const isPrivate = profile => profile.startsWith('real-') || process.env.PRIVATE === '1';

export const begin = (profile, dir, planned) => {
  const dataDir = path.join(ROOT, 'data', profile);
  const inputs = {};
  for (const f of INPUTS) {
    const p = path.join(dataDir, f);
    if (!fs.existsSync(p)) continue;
    const st = fs.statSync(p);
    inputs[f] = { bytes: st.size, mtime_ms: st.mtimeMs, ...sha256File(p) };
  }
  const configs = {};
  for (const f of [...SHARED, ...HARNESSES.map(h => path.join('bench', h))].flatMap(filesOf).sort()) configs[f] = sha256File(path.join(ROOT, f)).sha256;
  const configHash = createHash('sha256').update(JSON.stringify(configs)).digest('hex');
  const m = {
    contract: 'fair-manifest-1', profile, private: isPrivate(profile), run_id: process.env.FAIR_RUN_ID ?? null,
    part: process.env.FAIR_PART ?? null, lane: process.env.LANE ?? 'pinned', started_at: new Date().toISOString(),
    git: { commit: tryRun('git', ['-C', ROOT, 'rev-parse', 'HEAD']), dirty: (tryRun('git', ['-C', ROOT, 'status', '--porcelain']) ?? '') !== '' },
    host: { os: `${os.type()} ${os.release()}`, arch: os.arch(), cpus: os.cpus().length, cpu_model: os.cpus()[0]?.model ?? null, mem_bytes: os.totalmem(),
      power: (tryRun('pmset', ['-g', 'batt']) ?? '').split('\n')[0] || null, loadavg_at_start: os.loadavg() },
    tools: { node: process.versions.node, sqlite_in_node: process.versions.sqlite ?? null, pnpm: tryRun('pnpm', ['-v']), rustc: tryRun('rustc', ['-V']),
      chdb_python: tryRun(path.join(ROOT, 'bench/chdb/.venv/bin/python'), ['-V']), docker: tryRun('docker', ['version', '-f', '{{.Server.Version}}']) },
    server_lane: { SERVER_MEM: process.env.SERVER_MEM ?? '6g (default of bench/lane.sh)', SERVER_CPUS: process.env.SERVER_CPUS ?? '8 (default of bench/lane.sh)' },
    inputs, config_sha256: configHash, configs, planned,
  };
  fs.mkdirSync(dir, { recursive: true });
  fs.writeFileSync(manifestFile(dir, profile), JSON.stringify(m, null, 1));
  return m;
};

// The checks of one result file. Returns fixed codes, never a text of the file.
export const checkResult = (r, harness, needles = []) => {
  const codes = [];
  for (const id of QUERY_IDS) {
    const q = r.queries?.[id];
    if (!q) codes.push(`QUERY_${id}_MISSING`);
    else if (q.status === 'unsupported') { if (!(ALLOWED_UNSUPPORTED[harness] ?? []).includes(id)) codes.push(`UNSUPPORTED_NOT_ALLOWED_${id}`); }
    else if (q.status !== 'ok' || q.ok !== true) codes.push(`QUERY_${id}_FAIL`);
  }
  for (const [id, q] of Object.entries(r.queries ?? {})) if (!QUERY_IDS.includes(id) && (q.status !== 'ok' || q.ok !== true)) codes.push(`QUERY_${id}_FAIL`);
  if (r.disk_contract !== DISK_CONTRACT) codes.push('NO_DISK_CONTRACT');
  else {
    const s = r.disk_inventory?.snapshots ?? [];
    if (!s.length || s.some(x => !x.complete)) codes.push('DISK_INCOMPLETE');
    if (r.folder_file_bytes == null || r.folder_allocated_bytes == null) codes.push('DISK_SIZE_NULL');
  }
  if (!['RAM', 'OS-buffered', 'disk-synced'].includes(r.durability)) codes.push('NO_DURABILITY');
  if (r.caches_checked == null) codes.push('NO_CACHES_CHECKED');
  const text = JSON.stringify(r);
  if (needles.some(n => text.includes(n))) codes.push('PRIVATE_TEXT');
  return codes;
};

export const finish = (profile, dir) => {
  const m = JSON.parse(fs.readFileSync(manifestFile(dir, profile), 'utf8'));
  const stepsFile = path.join(dir, `steps-${tag(profile)}.ndjson`);
  const records = fs.existsSync(stepsFile) ? fs.readFileSync(stepsFile, 'utf8').split('\n').filter(Boolean).map(l => JSON.parse(l)) : [];
  const byStep = new Map(records.filter(r => r.run_id == null || r.run_id === m.run_id).map(r => [r.step, r]));
  // Needles of a private data set: none may be in a result file (bench/AGENTS.md). The whole needle values (a word, a
  // phrase), 3 characters or more. A common word can also be in the prose of a file: then the code is a false alarm,
  // and a person checks the file by hand (fail-closed).
  const truth = path.join(ROOT, 'data', profile, 'truth.json');
  const needles = m.private && fs.existsSync(truth) ? Object.values(JSON.parse(fs.readFileSync(truth, 'utf8')).needles ?? {}).map(String).filter(w => w.length >= 3) : [];
  const steps = m.planned.map(step => {
    const [harness, variant] = step.split(':');
    const rec = byStep.get(step);
    const file = `${harness}-${variant}-${profile}.json`;
    const out = { step, result_file: file, exit: rec?.exit ?? null, seconds: rec?.seconds ?? null, codes: [] };
    if (!rec) { out.codes.push('NOT_RUN'); return out; }
    if (rec.code === 'SKIPPED') { out.codes.push('SKIPPED'); return out; }
    if (rec.code !== 'OK') out.codes.push(rec.code);
    const p = path.join(dir, file);
    if (!fs.existsSync(p)) { out.codes.push('MISSING_RESULT'); return out; }
    let r;
    try { r = JSON.parse(fs.readFileSync(p, 'utf8')); } catch { out.codes.push('BAD_RESULT_JSON'); return out; }
    out.result_sha256 = sha256File(p).sha256;
    out.statuses = Object.fromEntries(Object.entries(r.queries ?? {}).map(([k, q]) => [k, q.status ?? null]));
    out.codes.push(...checkResult(r, harness, needles));
    return out;
  });
  // The inputs must be the files hashed at the start (a cheap check: size and mtime).
  const changed = Object.entries(m.inputs).filter(([f, x]) => {
    const p = path.join(ROOT, 'data', profile, f);
    return !fs.existsSync(p) || fs.statSync(p).size !== x.bytes || fs.statSync(p).mtimeMs !== x.mtime_ms;
  }).map(([f]) => f);
  const bad = steps.filter(s => s.codes.length);
  m.finished_at = new Date().toISOString();
  m.steps = steps;
  m.summary = {
    planned: steps.length, ok: steps.length - bad.length, not_ok: bad.length, inputs_changed: changed,
    codes: Object.fromEntries([...new Set(bad.flatMap(s => s.codes))].map(c => [c, bad.filter(s => s.codes.includes(c)).length])),
    publishable: bad.length === 0 && changed.length === 0,
  };
  fs.writeFileSync(manifestFile(dir, profile), JSON.stringify(m, null, 1));
  return m;
};

if (process.argv[1] && fs.realpathSync(process.argv[1]) === fs.realpathSync(fileURLToPath(import.meta.url))) {
  const [cmd, profile, dir, ...rest] = process.argv.slice(2);
  if (cmd === 'begin') begin(profile, path.resolve(dir), rest);
  else if (cmd === 'finish') {
    const m = finish(profile, path.resolve(dir));
    console.log(`manifest ${manifestFile(dir, profile)}: ${m.summary.ok}/${m.summary.planned} steps ok${m.summary.publishable ? ', publishable' : `, NOT publishable: ${JSON.stringify(m.summary.codes)}${m.summary.inputs_changed.length ? `, inputs changed: ${m.summary.inputs_changed}` : ''}`}`);
    process.exitCode = m.summary.publishable ? 0 : 1;
  } else { console.error('usage: node bench/fair-manifest.mjs begin|finish <profile> <results dir> [planned steps...]'); process.exit(2); }
}
