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
import { DISK_CONTRACT, STOP_SECONDS, atRest } from './fair-disk.mjs';
import { GATE_DEFAULTS } from './fair-quiet.mjs';
import { machine as hostMachine, power as hostPower } from './fair-host.mjs';

const ROOT = path.resolve(import.meta.dirname, '..');
export const QUERY_IDS = ['Q1', 'Q2', 'Q3', 'Q4', 'Q5', 'Q6', 'Q7', 'Q8'];
// A query a harness declares unsupported on purpose (bench/AGENTS.md): only these. Any other 'unsupported' is a FAIL.
export const ALLOWED_UNSUPPORTED = { lancedb: ['Q6'] };
// Allowed only on a data set where the condition holds (the truth of that data set, ctx.truth): OpenObserve Q7 when no
// span has an error (its schema then has no `error` field and its SQL refuses the filter: bench/openobserve/run.mjs).
export const ALLOWED_UNSUPPORTED_IF = { openobserve: { Q7: truth => truth?.q7_traces === 0 } };
const INPUTS = ['spans.ndjson', 'truth.json', 'q4-ref.ndjson', 'extra.ndjson', 'truth-extra.json'];
// The files a run reads besides the data: shared code, harnesses, configs, locks. Folders of stores, builds and
// virtual environments are skipped.
const SKIP = new Set(['.data', 'index', 'target', '.venv', 'node_modules', '__pycache__']);
const HARNESSES = ['magpie/run.sh', 'magpie/Cargo.toml', 'magpie/src/main.rs', 'sqlite', 'duckdb', 'tantivy', 'lancedb', 'chdb', 'clickhouse', 'quickwit',
  'greptimedb', 'postgres', 'paradedb', 'elasticsearch', 'doris', 'openobserve', 'lanes'];
const SHARED = ['bench/fair.mjs', 'bench/fair.py', 'bench/fair-disk.mjs', 'bench/fair-step.mjs', 'bench/fair-quiet.mjs', 'bench/fair-host.mjs', 'bench/fair-manifest.mjs', 'bench/lane.sh',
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

// The versions of the plan (review TM2), built from the lane only, never from the calling shell: each server harness's
// image (the pin in its run.sh: IMAGE=${<VAR>:-<pin>}; the latest lane: bench/lanes/latest.env for that VAR) and the
// LanceDB package: the exact version the lane's checked-in package.json pins (the repo's; the latest lane: the one in
// its LANCEDB_LANE_DIR), never the installed one (review FM1: a stale install must not validate itself); null when that
// pin is not one exact version (begin then refuses a plan with LanceDB). The gate compares every result with it.
// The digest of a pin `<repo>:<tag>@sha256:<64 hex>` (every server image of both lanes, 2026-12-04: a tag can be pushed
// again, a digest cannot), else null. Docker refuses to run an image whose content is not that digest.
export const digestOf = ref => /@(sha256:[0-9a-f]{64})$/.exec(ref ?? '')?.[1] ?? null;
export const plannedVersions = (lane = 'pinned') => {
  const env = lane === 'latest' ? Object.fromEntries([...fs.readFileSync(path.join(ROOT, 'bench/lanes/latest.env'), 'utf8').matchAll(/^(\w+)=(.*)$/gm)].map(m => [m[1], m[2]])) : {};
  const images = {};
  for (const h of SERVERS) {
    const m = /^IMAGE=\$\{(\w+):-([^}]+)\}$/m.exec(fs.readFileSync(path.join(ROOT, 'bench', h, 'run.sh'), 'utf8'));
    if (!m) throw new Error(`bench/${h}/run.sh: no IMAGE=\${<VAR>:-<pin>} line`);
    images[h] = env[m[1]] ?? m[2];
  }
  const pin = JSON.parse(fs.readFileSync(path.join(ROOT, env.LANCEDB_LANE_DIR ?? '', 'package.json'), 'utf8')).dependencies?.['@lancedb/lancedb'];
  return { lane, images, lancedb: /^\d+\.\d+\.\d+$/.test(pin ?? '') ? pin : null };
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
  const versions = plannedVersions(process.env.LANE ?? 'pinned');
  if (planned.some(s => s.startsWith('lancedb:')) && !versions.lancedb) throw new Error('begin: the lane\'s package.json pins no exact @lancedb/lancedb version');
  const m = {
    contract: 'fair-manifest-1', profile, private: isPrivate(profile), run_id: process.env.FAIR_RUN_ID ?? null,
    part: process.env.FAIR_PART ?? null, lane: process.env.LANE ?? 'pinned', started_at: new Date().toISOString(),
    git: { commit: tryRun('git', ['-C', ROOT, 'rev-parse', 'HEAD']), dirty: (tryRun('git', ['-C', ROOT, 'status', '--porcelain']) ?? '') !== '' },
    // The machine (bench/fair-host.mjs): its type (an EC2 instance type, a Mac model), the power check of the runner.
    host: { os: `${os.type()} ${os.release()}`, platform: process.platform, arch: os.arch(), cpus: os.cpus().length, cpu_model: os.cpus()[0]?.model ?? null,
      mem_bytes: os.totalmem(), machine: hostMachine(), power: hostPower(), loadavg_at_start: os.loadavg() },
    tools: { node: process.versions.node, sqlite_in_node: process.versions.sqlite ?? null, pnpm: tryRun('pnpm', ['-v']), rustc: tryRun('rustc', ['-V']),
      chdb_python: tryRun(path.join(ROOT, 'bench/chdb/.venv/bin/python'), ['-V']), docker: tryRun('docker', ['version', '-f', '{{.Server.Version}}']) },
    server_lane: { SERVER_MEM: process.env.SERVER_MEM ?? '6g', SERVER_CPUS: process.env.SERVER_CPUS ?? '8' }, // the defaults of bench/lane.sh
    versions,
    keep_stores: process.env.KEEP_STORES === '1',
    untimed: process.env.FAIR_UNTIMED === '1', // a check of answers only (bench/run-fair.sh): never publishable
    pieces: process.env.FAIR_PIECES === '1', // Magpie's stores with Options::pieces (bench/run-fair.sh FAIR_PIECES=1), the default of the product since D710
    heavy_wrap: process.env.FAIR_HEAVY_WRAP || null, // a command each build and step ran under (bench/run-fair.sh), e.g. a heavy-job slot
    // bench/fair-quiet.mjs: the limits of this run; a timed run with other limits than GATE_DEFAULTS is not publishable
    quiet_gate: { max_load: Number(process.env.FAIR_MAX_LOAD ?? GATE_DEFAULTS.max_load), timed_max_load: Number(process.env.FAIR_TIMED_MAX_LOAD ?? GATE_DEFAULTS.timed_max_load),
      min_free_pct: Number(process.env.FAIR_MIN_FREE ?? GATE_DEFAULTS.min_free_pct) },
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
// Every named key there, each one passing (review RB3: an empty object is no evidence).
const keys = (o, names, ok) => !!o && typeof o === 'object' && names.every(k => k in o && ok(o[k]));
// What each harness must have read back in its query process (bench/FAIR-RUN.md "Caches"): the exact keys and values.
export const CACHE_EVIDENCE = {
  magpie: noCache, tantivy: noCache, lancedb: noCache,
  sqlite: c => String(c?.cache_size) === '-262144',
  duckdb: c => c?.access_mode === 'read_only',
  chdb: c => keys(c, ['use_query_cache', 'use_query_condition_cache'], is0),
  clickhouse: c => keys(c?.settings_before_queries, ['use_query_cache', 'use_query_condition_cache'], is0)
    && keys(c?.events_after_queries, ['QueryCacheHits', 'QueryCacheMisses', 'QueryConditionCacheHits', 'QueryConditionCacheMisses'], is0),
  quickwit: c => keys(c?.config_before_queries, ['partial_request_cache_capacity', 'predicate_cache_capacity'], is0) && c?.cache_hits_after_queries === 0,
  greptimedb: c => keys(c, ['region_engine.mito.selector_result_cache_size', 'region_engine.mito.range_result_cache_size',
    'region_engine.mito.prefilter_result_cache_size', 'region_engine.mito.index.result_cache_size'], is0),
  postgres: c => keys(c?.pg_settings, ['shared_buffers', 'effective_cache_size', 'work_mem', 'maintenance_work_mem', 'max_wal_size'], v => typeof v === 'string' && v !== ''),
  paradedb: c => CACHE_EVIDENCE.postgres(c) && !!c.paradedb_settings && typeof c.paradedb_settings === 'object',
  elasticsearch: c => keys(c?.index_settings, ['index.requests.cache.enable', 'index.queries.cache.enabled'], isFalse)
    && keys(c?.counters_before_queries, ['request_cache_hits', 'query_cache_hits'], Number.isInteger)
    && c.counters_after_queries?.request_cache_hits === c.counters_before_queries.request_cache_hits
    && c.counters_after_queries?.query_cache_hits === c.counters_before_queries.query_cache_hits,
  doris: c => keys(c, ['enable_sql_cache', 'enable_query_cache', 'enable_condition_cache', 'enable_inverted_index_query_cache'], isFalse),
  // the server's switch where the build has it; an open-source build has no such field (enterprise only at v1.2.0), and
  // then the counters (0 before and after the queries) and the env are the evidence (bench/openobserve/run.mjs)
  openobserve: c => (c?.server?.streaming_aggregation_enabled === false || (c?.server?.streaming_aggregation_enabled === null && c?.server?.build_type === 'opensource'))
    && ['counters_before_queries', 'counters_after_queries'].every(k => keys(c?.[k], ['result_cache_items', 'aggregation_cache_items', 'inverted_index_result_cache_files'], is0))
    && keys(c?.container_env, ['ZO_RESULT_CACHE_ENABLED', 'ZO_INVERTED_INDEX_RESULT_CACHE_ENABLED', 'ZO_FEATURE_QUERY_STREAMING_AGGS'], isFalse),
};
// The lane limits Docker must have applied (bench/lane.sh), from the manifest's server lane.
export const laneLimits = ({ SERVER_MEM = '6g', SERVER_CPUS = '8' } = {}) => {
  const m = /^(\d+)([gm])$/.exec(SERVER_MEM);
  const memory = m ? Number(m[1]) * (m[2] === 'g' ? 1024 : 1) * 1048576 : null;
  return { memory_bytes: memory, memory_swap_bytes: memory, nano_cpus: Math.round(Number(SERVER_CPUS) * 1e9) };
};

// A clean shutdown (review TB3), from the record of `rest` (bench/fair-disk.mjs): the server ran until `rest` stopped it,
// stopped before the SIGKILL at the end of the stop time, was not OOM-killed, Docker gave no error, and the exit code is
// one its engine gives after a clean stop: 0, and
//   elasticsearch: 143 too: on SIGTERM the JVM runs its shutdown hooks (Elasticsearch closes the node in one), then exits
//     128+15 (java.lang.Terminator: Shutdown.exit(sig + 0200)); tini (PID 1 of the 9.5.7 image) passes the code on;
//   doris: none: the all-in-one image's entry_point.sh (4.1.5) stops BE and FE with stop_be.sh / stop_fe.sh, which send
//     SIGKILL (signum=9 without --grace): there is no clean stop yet, so no Doris result is publishable (FAIR-RUN.md).
export const CLEAN_EXIT = { elasticsearch: [0, 143], doris: [] };
export const cleanStop = (harness, d) => d?.running_before_stop === true && (CLEAN_EXIT[harness] ?? [0]).includes(d.exit_code)
  && d.oom_killed === false && d.error === '' && time(d.stop_ms) && d.stop_ms < STOP_SECONDS * 1000;

const snapshotOk = x => x?.complete === true && int(x.folder_file_bytes?.bytes) && int(x.folder_allocated_bytes?.bytes)
  && (x.published_file_bytes?.bytes === null ? !!x.published_file_bytes.reason
    : int(x.published_file_bytes?.bytes) && typeof x.published_file_bytes.exact === 'boolean' && !!x.published_file_bytes.method);

// The checks of one result file against the protocol and the plan, fixed codes only, never a text of the file:
//   identity (RB2): engine, profile and variant are the planned step's;
//   every expected query with 1 cold and 7 warm times, all 8 repetitions (B5);
//   the load: ingest time and raw bytes (the bytes of the hashed spans.ndjson) (RB3);
//   the disk (RB3, RB5): the first snapshot at rest (load process exited; a server's container stopped, the container of
//   this result), every snapshot complete, an after-queries one; the sizes only in the snapshot (top-level copies, if a
//   file has them, must be equal);
//   a server's clean shutdown before the at-rest snapshot (TB3);
//   durability, the cache evidence of its engine (exact keys), the runtime record (a server: the lane limits Docker applied,
//   the daemon id, TM1); the image or package version of the plan (TM2);
//   the run id and config hash of this manifest (B4).
//   ctx: { profile, variant, needles, run_id, config_sha256, raw_bytes, lane, versions }
export const checkResult = (r, harness, ctx = {}) => {
  const { profile = '', needles = [] } = Array.isArray(ctx) ? { needles: ctx } : ctx;
  const codes = [];
  if (r.engine !== harness || (ctx.profile !== undefined && r.profile !== ctx.profile) || (ctx.variant !== undefined && r.variant !== ctx.variant)) codes.push('IDENTITY');
  const expected = [...QUERY_IDS, ...(harness === 'magpie' && !profile.startsWith('real-') ? EXTRA_IDS : [])];
  for (const id of expected) {
    const q = r.queries?.[id];
    if (!q) { codes.push(`QUERY_${id}_MISSING`); continue; }
    if (q.status === 'unsupported') {
      if (!(ALLOWED_UNSUPPORTED[harness] ?? []).includes(id) && !(ALLOWED_UNSUPPORTED_IF[harness]?.[id]?.(ctx.truth) === true)) codes.push(`UNSUPPORTED_NOT_ALLOWED_${id}`);
      continue;
    }
    if (q.status !== 'ok' || q.ok !== true) { codes.push(`QUERY_${id}_FAIL`); continue; }
    if (!time(q.cold_ms) || !Array.isArray(q.warm_ms) || q.warm_ms.length !== RUNS - 1 || !q.warm_ms.every(time)) codes.push(`QUERY_${id}_TIMES`);
  }
  for (const [id, q] of Object.entries(r.queries ?? {})) if (!expected.includes(id) && (q.status !== 'ok' || q.ok !== true)) codes.push(`QUERY_${id}_FAIL`);
  // A run of fewer repetitions (MAGPIE_BENCH_RUNS) checks answers only: never a published time.
  if (r.runs_per_query != null && r.runs_per_query !== RUNS) codes.push('REDUCED_RUNS');
  if (harness === 'magpie' && (r.runs_per_query !== RUNS || (expected.length > QUERY_IDS.length && r.runs_per_query_extra !== RUNS))) codes.push('REDUCED_RUNS');
  if (!(typeof r.ingest_seconds === 'number' && Number.isFinite(r.ingest_seconds) && r.ingest_seconds > 0)) codes.push('NO_INGEST_TIME');
  if (!int(r.raw_bytes) || r.raw_bytes === 0 || (ctx.raw_bytes != null && r.raw_bytes !== ctx.raw_bytes)) codes.push('RAW_BYTES');
  if (r.disk_contract !== DISK_CONTRACT) codes.push('NO_DISK_CONTRACT');
  else {
    const s = r.disk_inventory?.snapshots ?? [];
    const head = s[0];
    const server = SERVERS.includes(harness);
    if (r.disk_inventory?.headline_phase !== 'at-rest' || !atRest(head) || !s.some(x => x.phase === 'after-queries')
      || (server ? head.lifecycle.server !== 'stopped' || head.lifecycle.container !== r.runtime?.container?.id : head.lifecycle.server !== 'none')) codes.push('DISK_PHASES');
    if (!s.length || !s.every(snapshotOk)) codes.push('DISK_INCOMPLETE');
    if (server && !cleanStop(harness, head?.lifecycle?.shutdown)) codes.push('UNCLEAN_SHUTDOWN');
    // One source: the sizes are those of the snapshot. A file that also has top-level copies must have the same numbers.
    const copies = [['folder_file_bytes', head?.folder_file_bytes?.bytes], ['folder_allocated_bytes', head?.folder_allocated_bytes?.bytes],
      ['published_file_bytes', head?.published_file_bytes?.bytes], ['published_exact', head?.published_file_bytes?.exact]];
    if (copies.some(([k, v]) => k in r && r[k] !== v)) codes.push('HEADLINE_MISMATCH');
  }
  if (!['RAM', 'OS-buffered', 'disk-synced'].includes(r.durability) || !r.durability_note) codes.push('NO_DURABILITY');
  if (r.caches_checked == null) codes.push('NO_CACHES_CHECKED');
  else if (!(CACHE_EVIDENCE[harness]?.(r.caches_checked))) codes.push('NO_CACHE_EVIDENCE');
  if (SERVERS.includes(harness)) {
    const c = r.runtime?.container, want = laneLimits(ctx.lane);
    if (typeof c?.image_id !== 'string' || typeof c?.id !== 'string' || !Array.isArray(c?.repo_digests) || !c.docker_vm?.id
      || Object.entries(want).some(([k, v]) => c[k] !== v)) codes.push('NO_RUNTIME');
  } else if (!int(r.runtime?.memory?.query_peak_rss_bytes)) codes.push('NO_RUNTIME');
  // The image or package version is the plan's (review TM2): never one a calling shell gave. A pin with a digest
  // (2026-12-04) also needs that digest in the repo digests Docker reported for the image that ran.
  const pinned = digestOf(ctx.versions?.images?.[harness]);
  if (ctx.versions && (SERVERS.includes(harness) ? r.runtime?.container?.image_ref !== ctx.versions.images?.[harness]
      || (pinned && !(r.runtime?.container?.repo_digests ?? []).some(d => typeof d === 'string' && d.endsWith(`@${pinned}`)))
    : harness === 'lancedb' && r.packages?.['@lancedb/lancedb'] !== ctx.versions.lancedb)) codes.push('VERSION_NOT_PLANNED');
  if (ctx.run_id !== undefined && (r.fair_run?.run_id !== ctx.run_id || r.fair_run?.config_sha256 !== ctx.config_sha256)) codes.push('STALE_RESULT');
  const text = JSON.stringify(r);
  if (needles.some(n => text.includes(n))) codes.push('PRIVATE_TEXT');
  return codes;
};

// The runner checks every planned step needs (review RB3), derived from the plan: its containers shown gone and its run
// root removed (or kept on purpose with KEEP_STORES=1). A check that is missing counts like one that failed.
export const requiredRunnerChecks = m => m.planned.flatMap(step => [
  { step: `containers:${step}`, ok: ['OK'] },
  { step: `root:${step}`, ok: m.keep_stores ? ['OK', 'KEPT'] : ['OK'] },
]);

// A record of the runner itself (not a step): a container cleanup or a store release, OK or failed (review B3).
export const record = (dir, profile, step, code, extra = {}) =>
  fs.appendFileSync(path.join(dir, `steps-${tag(profile)}.ndjson`), JSON.stringify({ step, run_id: process.env.FAIR_RUN_ID ?? null, code, ...extra }) + '\n');

export const finish = (profile, dir, opts = {}) => {
  const m = JSON.parse(fs.readFileSync(manifestFile(dir, profile), 'utf8'));
  const stepsFile = path.join(dir, `steps-${tag(profile)}.ndjson`);
  const records = fs.existsSync(stepsFile) ? fs.readFileSync(stepsFile, 'utf8').split('\n').filter(Boolean).map(l => JSON.parse(l)) : [];
  const own = records.filter(r => r.run_id === m.run_id);
  const byStep = new Map(own.filter(r => m.planned.includes(r.step)).map(r => [r.step, r]));
  // Records that are not a planned step: the runner's own checks. Every check the plan needs must be there and passed
  // (review RB3: an absent record is not a clean one); any other failed runner record counts too.
  const runner = own.filter(r => !m.planned.includes(r.step)).map(r => ({ step: r.step, code: r.code }));
  // A timed run on a quiet machine only (review F1 of 926e036): no heavy-job wrapper (it means other sessions run), and the
  // gate's timed limits as GATE_DEFAULTS (a load under 2, free memory over 40%); each step's own reading is checked below.
  const qg = m.quiet_gate;
  const gateChanged = !qg || qg.timed_max_load !== GATE_DEFAULTS.timed_max_load || qg.min_free_pct !== GATE_DEFAULTS.min_free_pct;
  const runnerBad = [
    ...(m.untimed ? [{ step: 'run', code: 'UNTIMED' }] : []),
    ...(!m.untimed && m.heavy_wrap ? [{ step: 'run', code: 'HEAVY_WRAP' }] : []),
    ...(!m.untimed && gateChanged ? [{ step: 'run', code: 'QUIET_GATE_CHANGED' }] : []),
    ...requiredRunnerChecks(m).flatMap(({ step, ok }) => {
      const got = runner.filter(r => r.step === step);
      return !got.length ? [{ step, code: 'MISSING_RUNNER_CHECK' }] : got.filter(r => !ok.includes(r.code));
    }),
    ...runner.filter(r => !requiredRunnerChecks(m).some(q => q.step === r.step) && r.code !== 'OK'),
  ];
  // Needles of a private data set: none may be in a result file (bench/AGENTS.md). The whole needle values (a word, a
  // phrase), 3 characters or more. A common word can also be in the prose of a file: then the code is a false alarm,
  // and a person checks the file by hand (fail-closed).
  const truth = path.join(ROOT, 'data', profile, 'truth.json');
  const truthJson = fs.existsSync(truth) ? JSON.parse(fs.readFileSync(truth, 'utf8')) : null; // for ALLOWED_UNSUPPORTED_IF
  const needles = m.private && truthJson ? Object.values(truthJson.needles ?? {}).map(String).filter(w => w.length >= 3) : [];
  const steps = m.planned.map(step => {
    const [harness, variant] = step.split(':');
    const rec = byStep.get(step);
    // A pieces-on run (FAIR_PIECES=1, Magpie only): bench/magpie/run.sh names the file <variant>-pieces and the variant <variant>+pieces.
    const pz = m.pieces === true && harness === 'magpie';
    const file = `${harness}-${variant}${pz ? '-pieces' : ''}-${profile}.json`;
    const out = { step, result_file: file, exit: rec?.exit ?? null, seconds: rec?.seconds ?? null, codes: [] };
    if (!rec) { out.codes.push('NOT_RUN'); return out; }
    if (rec.code === 'SKIPPED') { out.codes.push('SKIPPED'); return out; }
    if (rec.code !== 'OK') out.codes.push(rec.code);
    // The load the gate read just before this step started (bench/fair-step.mjs `gate`): a timed step needs one under the
    // timed limit; a step with no reading is not shown to have started on a quiet machine.
    if (!m.untimed) {
      out.gate = rec.gate ?? null;
      if (!rec.gate || !Number.isFinite(rec.gate.load)) out.codes.push('NO_GATE_RECORD');
      else if (!(rec.gate.load < GATE_DEFAULTS.timed_max_load)) out.codes.push('BUSY_AT_START');
    }
    const p = path.join(dir, file);
    if (!fs.existsSync(p)) { out.codes.push('MISSING_RESULT'); return out; }
    let r;
    try { r = JSON.parse(fs.readFileSync(p, 'utf8')); } catch { out.codes.push('BAD_RESULT_JSON'); return out; }
    out.result_sha256 = sha256File(p).sha256;
    out.statuses = Object.fromEntries(Object.entries(r.queries ?? {}).map(([k, q]) => [k, q.status ?? null]));
    out.codes.push(...checkResult(r, harness, { profile, variant: pz ? `${variant}+pieces` : variant, needles, run_id: m.run_id, config_sha256: m.config_sha256,
      raw_bytes: m.inputs?.['spans.ndjson']?.bytes, lane: m.server_lane, versions: m.versions ?? {}, truth: truthJson }));
    // The store was built as the plan says: pieces on only in a pieces run (Magpie's result says `pieces`).
    if (harness === 'magpie' && (r.pieces === true) !== pz) out.codes.push('PIECES_MISMATCH');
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
  // images <step>...: the image of each planned server step, from the lane (LANE), one per line, each once. The runner
  // checks that every one is on its Docker before the first step (bench/run-fair.sh docker_part).
  if (cmd === 'images') { const v = plannedVersions(process.env.LANE ?? 'pinned'); console.log([...new Set(process.argv.slice(3).map(s => v.images[s.split(':')[0]]).filter(Boolean))].join('\n')); }
  else if (cmd === 'begin') { const m = begin(profile, path.resolve(dir), rest); console.log(m.config_sha256); }
  else if (cmd === 'record') record(path.resolve(dir), profile, rest[0], rest[1]);
  else if (cmd === 'finish') {
    const m = finish(profile, path.resolve(dir));
    const why = [JSON.stringify(m.summary.codes), m.summary.inputs_changed.length && `inputs changed: ${m.summary.inputs_changed}`,
      m.summary.inputs_not_hashed.length && `inputs not hashed at the start: ${m.summary.inputs_not_hashed}`, m.summary.config_changed && 'harness or config files changed during the run'].filter(Boolean).join(', ');
    console.log(`manifest ${manifestFile(dir, profile)}: ${m.summary.ok}/${m.summary.planned} steps ok${m.summary.publishable ? ', publishable' : `, NOT publishable: ${why}`}`);
    process.exitCode = m.summary.publishable ? 0 : 1;
  } else { console.error('usage: node bench/fair-manifest.mjs begin|finish <profile> <results dir> [planned steps...] | images <planned steps...>'); process.exit(2); }
}
