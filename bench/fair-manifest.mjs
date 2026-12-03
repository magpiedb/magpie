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
const SHARED = ['bench/fair.mjs', 'bench/fair.py', 'bench/fair-disk.mjs', 'bench/fair-step.mjs', 'bench/fair-manifest.mjs', 'bench/fair-store.mjs', 'bench/lane.sh',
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

// The inputs a plan reads (review M4): every step reads the data, the truth and the Q4 reference; Magpie also the
// extra data and its truth (Q12..Q23), except on a real data set. bench/run-fair.sh makes them all BEFORE begin.
export const requiredInputs = (profile, planned) => [...INPUTS.slice(0, 3),
  ...(planned.some(s => s.startsWith('magpie:')) && !profile.startsWith('real-') ? INPUTS.slice(3) : [])];
// The sha256 of every harness, config and lock file the run reads.
export const configHashes = () => {
  const configs = {};
  for (const f of [...SHARED, ...HARNESSES.map(h => path.join('bench', h))].flatMap(filesOf).sort()) configs[f] = sha256File(path.join(ROOT, f)).sha256;
  return { configs, config_sha256: createHash('sha256').update(JSON.stringify(configs)).digest('hex') };
};

export const begin = (profile, dir, planned, { dataDir = path.join(ROOT, 'data', profile) } = {}) => {
  const required = requiredInputs(profile, planned);
  const missing = required.filter(f => !fs.existsSync(path.join(dataDir, f)));
  if (missing.length) throw new Error(`begin: inputs missing before the first step: ${missing} (bench/run-fair.sh makes them first)`);
  const inputs = {};
  for (const f of INPUTS) {
    const p = path.join(dataDir, f);
    if (!fs.existsSync(p)) continue;
    const st = fs.statSync(p);
    inputs[f] = { bytes: st.size, mtime_ms: st.mtimeMs, ...sha256File(p) };
  }
  const { configs, config_sha256: configHash } = configHashes();
  const m = {
    contract: 'fair-manifest-1', profile, private: isPrivate(profile), run_id: process.env.FAIR_RUN_ID ?? null,
    part: process.env.FAIR_PART ?? null, lane: process.env.LANE ?? 'pinned', started_at: new Date().toISOString(),
    git: { commit: tryRun('git', ['-C', ROOT, 'rev-parse', 'HEAD']), dirty: (tryRun('git', ['-C', ROOT, 'status', '--porcelain']) ?? '') !== '' },
    host: { os: `${os.type()} ${os.release()}`, arch: os.arch(), cpus: os.cpus().length, cpu_model: os.cpus()[0]?.model ?? null, mem_bytes: os.totalmem(),
      power: (tryRun('pmset', ['-g', 'batt']) ?? '').split('\n')[0] || null, loadavg_at_start: os.loadavg() },
    tools: { node: process.versions.node, sqlite_in_node: process.versions.sqlite ?? null, pnpm: tryRun('pnpm', ['-v']), rustc: tryRun('rustc', ['-V']),
      chdb_python: tryRun(path.join(ROOT, 'bench/chdb/.venv/bin/python'), ['-V']), docker: tryRun('docker', ['version', '-f', '{{.Server.Version}}']) },
    server_lane: { SERVER_MEM: process.env.SERVER_MEM ?? '6g (default of bench/lane.sh)', SERVER_CPUS: process.env.SERVER_CPUS ?? '8 (default of bench/lane.sh)' },
    required_inputs: required, inputs, config_sha256: configHash, configs, planned,
  };
  fs.mkdirSync(dir, { recursive: true });
  fs.writeFileSync(manifestFile(dir, profile), JSON.stringify(m, null, 1));
  return m;
};

export const EXTRA_IDS = ['Q12', 'Q13', 'Q14', 'Q15', 'Q16a', 'Q16b', 'Q17', 'Q18', 'Q19', 'Q20', 'Q21a', 'Q21b', 'Q22', 'Q23'];
export const SERVERS = ['clickhouse', 'quickwit', 'greptimedb', 'postgres', 'paradedb', 'elasticsearch', 'doris', 'openobserve'];
const RUNS = 8; // bench/SPEC.md "Protocol": 1 cold run, 7 warm runs
const time = x => typeof x === 'number' && Number.isFinite(x) && x >= 0;
const int = x => Number.isSafeInteger(x) && x >= 0;
const is0 = v => v === 0 || v === '0';
const isFalse = v => v === false || v === 'false';
const noCache = c => typeof c === 'string' && c.startsWith('nothing to read back');
// What each harness must have read back in its query process (bench/FAIR-RUN.md "Caches"): the evidence, not a word.
export const CACHE_EVIDENCE = {
  magpie: noCache, tantivy: noCache, lancedb: noCache,
  sqlite: c => String(c?.cache_size) === '-262144',
  duckdb: c => c?.access_mode === 'read_only',
  chdb: c => is0(c?.use_query_cache) && is0(c?.use_query_condition_cache),
  clickhouse: c => is0(c?.settings_before_queries?.use_query_cache) && is0(c?.settings_before_queries?.use_query_condition_cache)
    && !!c?.events_after_queries && Object.values(c.events_after_queries).length === 4 && Object.values(c.events_after_queries).every(is0),
  quickwit: c => is0(c?.config_before_queries?.partial_request_cache_capacity) && is0(c?.config_before_queries?.predicate_cache_capacity) && c?.cache_hits_after_queries === 0,
  greptimedb: c => !!c && Object.keys(c).length === 4 && Object.values(c).every(is0),
  postgres: c => !!c?.pg_settings && typeof c.pg_settings === 'object' && Object.keys(c.pg_settings).length > 0,
  paradedb: c => !!c?.pg_settings && !!c?.paradedb_settings,
  elasticsearch: c => isFalse(c?.index_settings?.['index.requests.cache.enable']) && isFalse(c?.index_settings?.['index.queries.cache.enabled'])
    && Number.isInteger(c?.counters_before_queries?.request_cache_hits) && c.counters_after_queries?.request_cache_hits === c.counters_before_queries.request_cache_hits
    && Number.isInteger(c?.counters_before_queries?.query_cache_hits) && c.counters_after_queries?.query_cache_hits === c.counters_before_queries.query_cache_hits,
  doris: c => ['enable_sql_cache', 'enable_query_cache', 'enable_condition_cache', 'enable_inverted_index_query_cache'].every(k => isFalse(c?.[k])),
  openobserve: c => c?.server?.streaming_aggregation_enabled === false && !!c?.counters_before_queries && !!c?.counters_after_queries
    && Object.values(c.counters_before_queries).every(is0) && Object.values(c.counters_after_queries).every(is0),
};

const snapshotOk = x => x?.complete === true && int(x.folder_file_bytes?.bytes) && int(x.folder_allocated_bytes?.bytes)
  && (x.published_file_bytes?.bytes === null ? !!x.published_file_bytes.reason
    : int(x.published_file_bytes?.bytes) && typeof x.published_file_bytes.exact === 'boolean' && !!x.published_file_bytes.method);

// The checks of one result file against the protocol (review B5): every expected query with 1 cold and 7 warm times,
// all 8 repetitions, both disk snapshots with their real fields, the cache evidence of its engine, the runtime record,
// and (review B4) the run id and config hash of this manifest. Returns fixed codes, never a text of the file.
//   ctx: { profile, needles, run_id, config_sha256 }
export const checkResult = (r, harness, ctx = {}) => {
  const { profile = '', needles = [] } = Array.isArray(ctx) ? { needles: ctx } : ctx;
  const codes = [];
  const expected = [...QUERY_IDS, ...(harness === 'magpie' && !profile.startsWith('real-') ? EXTRA_IDS : [])];
  for (const id of expected) {
    const q = r.queries?.[id];
    if (!q) { codes.push(`QUERY_${id}_MISSING`); continue; }
    if (q.status === 'unsupported') { if (!(ALLOWED_UNSUPPORTED[harness] ?? []).includes(id)) codes.push(`UNSUPPORTED_NOT_ALLOWED_${id}`); continue; }
    if (q.status !== 'ok' || q.ok !== true) { codes.push(`QUERY_${id}_FAIL`); continue; }
    if (!time(q.cold_ms) || !Array.isArray(q.warm_ms) || q.warm_ms.length !== RUNS - 1 || !q.warm_ms.every(time)) codes.push(`QUERY_${id}_TIMES`);
  }
  for (const [id, q] of Object.entries(r.queries ?? {})) if (!expected.includes(id) && (q.status !== 'ok' || q.ok !== true)) codes.push(`QUERY_${id}_FAIL`);
  // A run of fewer repetitions (MAGPIE_BENCH_RUNS) checks answers only: never a published time.
  if (r.runs_per_query != null && r.runs_per_query !== RUNS) codes.push('REDUCED_RUNS');
  if (harness === 'magpie' && (r.runs_per_query !== RUNS || (expected.length > QUERY_IDS.length && r.runs_per_query_extra !== RUNS))) codes.push('REDUCED_RUNS');
  if (r.disk_contract !== DISK_CONTRACT) codes.push('NO_DISK_CONTRACT');
  else {
    const s = r.disk_inventory?.snapshots ?? [];
    if (r.disk_inventory?.headline_phase !== 'after-load' || s[0]?.phase !== 'after-load' || !s.some(x => x.phase === 'after-queries')) codes.push('DISK_PHASES');
    if (!s.length || !s.every(snapshotOk)) codes.push('DISK_INCOMPLETE');
    if (!int(r.folder_file_bytes) || !int(r.folder_allocated_bytes)) codes.push('DISK_SIZE_NULL');
    if (r.published_file_bytes === null ? r.published_exact !== null : !int(r.published_file_bytes) || typeof r.published_exact !== 'boolean') codes.push('DISK_PUBLISHED');
  }
  if (!['RAM', 'OS-buffered', 'disk-synced'].includes(r.durability) || !r.durability_note) codes.push('NO_DURABILITY');
  if (r.caches_checked == null) codes.push('NO_CACHES_CHECKED');
  else if (!(CACHE_EVIDENCE[harness]?.(r.caches_checked))) codes.push('NO_CACHE_EVIDENCE');
  if (SERVERS.includes(harness) ? typeof r.runtime?.container?.image_id !== 'string' : !int(r.runtime?.memory?.query_peak_rss_bytes)) codes.push('NO_RUNTIME');
  if (ctx.run_id !== undefined && (r.fair_run?.run_id !== ctx.run_id || r.fair_run?.config_sha256 !== ctx.config_sha256)) codes.push('STALE_RESULT');
  const text = JSON.stringify(r);
  if (needles.some(n => text.includes(n))) codes.push('PRIVATE_TEXT');
  return codes;
};

// A record of the runner itself (not a step): a container cleanup or a store release, OK or failed (review B3).
export const record = (dir, profile, step, code, extra = {}) =>
  fs.appendFileSync(path.join(dir, `steps-${tag(profile)}.ndjson`), JSON.stringify({ step, run_id: process.env.FAIR_RUN_ID ?? null, code, ...extra }) + '\n');

export const finish = (profile, dir, opts = {}) => {
  const m = JSON.parse(fs.readFileSync(manifestFile(dir, profile), 'utf8'));
  const stepsFile = path.join(dir, `steps-${tag(profile)}.ndjson`);
  const records = fs.existsSync(stepsFile) ? fs.readFileSync(stepsFile, 'utf8').split('\n').filter(Boolean).map(l => JSON.parse(l)) : [];
  const own = records.filter(r => r.run_id === m.run_id);
  const byStep = new Map(own.filter(r => m.planned.includes(r.step)).map(r => [r.step, r]));
  // Records that are not a planned step: the runner's own checks (container cleanup, store release). Any failure there
  // makes the run not publishable (review B3), even when every step passed.
  const runner = own.filter(r => !m.planned.includes(r.step)).map(r => ({ step: r.step, code: r.code }));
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
    out.codes.push(...checkResult(r, harness, { profile, needles, run_id: m.run_id, config_sha256: m.config_sha256 }));
    return out;
  });
  // The inputs must be the files hashed at the start (a cheap check: size and mtime), and every input the plan needs
  // must have been hashed then (review M4).
  const dataDir = opts.dataDir ?? path.join(ROOT, 'data', profile);
  const changed = Object.entries(m.inputs ?? {}).filter(([f, x]) => {
    const p = path.join(dataDir, f);
    return !fs.existsSync(p) || fs.statSync(p).size !== x.bytes || fs.statSync(p).mtimeMs !== x.mtime_ms;
  }).map(([f]) => f);
  const unhashed = (m.required_inputs ?? requiredInputs(profile, m.planned)).filter(f => !m.inputs?.[f]);
  // The harness and config files must still be the ones hashed at the start (review B4).
  const configChanged = opts.checkConfig === false ? false : configHashes().config_sha256 !== m.config_sha256;
  const runnerBad = runner.filter(r => r.code !== 'OK');
  const bad = steps.filter(s => s.codes.length);
  m.finished_at = new Date().toISOString();
  m.steps = steps;
  m.runner_checks = runner;
  m.summary = {
    planned: steps.length, ok: steps.length - bad.length, not_ok: bad.length, inputs_changed: changed, inputs_not_hashed: unhashed,
    config_changed: configChanged, runner_failures: runnerBad.length,
    codes: Object.fromEntries([...new Set([...bad.flatMap(s => s.codes), ...runnerBad.map(r => r.code)])].map(c => [c, bad.filter(s => s.codes.includes(c)).length + runnerBad.filter(r => r.code === c).length])),
    publishable: bad.length === 0 && changed.length === 0 && unhashed.length === 0 && !configChanged && runnerBad.length === 0,
  };
  fs.writeFileSync(manifestFile(dir, profile), JSON.stringify(m, null, 1));
  return m;
};

if (process.argv[1] && fs.realpathSync(process.argv[1]) === fs.realpathSync(fileURLToPath(import.meta.url))) {
  const [cmd, profile, dir, ...rest] = process.argv.slice(2);
  if (cmd === 'begin') { const m = begin(profile, path.resolve(dir), rest); console.log(m.config_sha256); }
  else if (cmd === 'record') record(path.resolve(dir), profile, rest[0], rest[1]);
  else if (cmd === 'finish') {
    const m = finish(profile, path.resolve(dir));
    const why = [JSON.stringify(m.summary.codes), m.summary.inputs_changed.length && `inputs changed: ${m.summary.inputs_changed}`,
      m.summary.inputs_not_hashed.length && `inputs not hashed at the start: ${m.summary.inputs_not_hashed}`, m.summary.config_changed && 'harness or config files changed during the run'].filter(Boolean).join(', ');
    console.log(`manifest ${manifestFile(dir, profile)}: ${m.summary.ok}/${m.summary.planned} steps ok${m.summary.publishable ? ', publishable' : `, NOT publishable: ${why}`}`);
    process.exitCode = m.summary.publishable ? 0 : 1;
  } else { console.error('usage: node bench/fair-manifest.mjs begin|finish <profile> <results dir> [planned steps...]'); process.exit(2); }
}
