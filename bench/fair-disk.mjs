// The disk inventory of the fair re-run (ANU-70): ONE contract for every engine, Magpie too (bench/FAIR-RUN.md "Disk").
// Three sizes, each reported on its own, never folded into one number:
//   folder_file_bytes (W):      the lengths (st_size) of every regular file under the store's roots, each inode once,
//                               symlinks not followed. WAL, metadata, caches, logs and old files all count.
//   folder_allocated_bytes (A): what the host file system allocated for the same roots: one `du -sk` over all roots.
//   published_file_bytes (L):   the engine's live data: the files its manifest or catalog names now (exact: true), or a
//                               figure of the engine's API (exact: false, a proxy). null when not established, with the
//                               reason. A size that is not known is null, never 0.
// A snapshot says its phase, its roots, its file counts and a breakdown of W by kind. A symlink whose target is not
// inside the roots (or does not exist), a file that cannot be read, or files that keep changing make the inventory
// incomplete: its W and A are then null, with the problem codes.
//
// One state for every engine (reviews RB5, TB3): the headline snapshot is 'at-rest': the load process has EXITED and a
// server container is STOPPED by `rest` itself, its shutdown outcome recorded (the gate accepts only a clean one), and
// only then is the folder measured, by that separate process. The load writes a rest plan (restPlan) into its state file
// instead of measuring; L is read from the stopped store's own metadata (resolvePublished, review TB2).
//
// CLI (one implementation of the walk for the JS, Rust and Python harnesses):
//   node bench/fair-disk.mjs rest <state file> [--container <id>]          the at-rest snapshot of the plan, into the state file
//   node bench/fair-disk.mjs snapshot <engine> <phase> <published JSON> <root>...   prints a snapshot (JSON)
//   node bench/fair-disk.mjs fields <JSON {snapshots, legacy: {bytes, note}}>         prints the result fields (JSON)
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { execFileSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

// fair-disk-4 (review of 6d0b7a3): fair-disk-3 (the headline 'at-rest', L in the same stable walk as W and A, the sizes
// only in the snapshot) and: L read from the stopped store (TB2), the server's shutdown outcome in the lifecycle (TB3).
export const DISK_CONTRACT = 'fair-disk-4';
const ROOT = path.resolve(import.meta.dirname, '..');
export const KINDS = ['data', 'wal', 'metadata', 'cache', 'logs', 'temp', 'trash', 'other'];
export const PHASES = ['at-rest', 'after-queries'];

// The breakdown rules of the engines that call the CLI or share this file (regex on the path relative to its root, with
// '/' separators; the first match wins; no match = 'other'). The server harnesses pass their own rules.
export const RULES = {
  // A Magpie store: span index in the folder, traces/ index, wal/ (write log), spool/ (records of a store with no log),
  // store.json (the door, crates/core/src/door.rs), Tantivy's meta.json / .managed.json / lock files.
  magpie: [[/^(wal|spool)\//, 'wal'], [/\.tmp$/, 'temp'], [/(^|\/)(meta\.json|\.managed\.json|store\.json|[^/]*\.lock)$/, 'metadata'], [/./, 'data']],
  tantivy: [[/\.tmp$/, 'temp'], [/(^|\/)(meta\.json|\.managed\.json|[^/]*\.lock)$/, 'metadata'], [/./, 'data']],
  // chDB on a path: store/<3>/<uuid>/<part>/ (tables, system log tables too), metadata/ (DDL), tmp/, format_version.txt.
  chdb: [[/^tmp\//, 'temp'], [/(^|\/)detached\//, 'trash'], [/^store\//, 'data'],
    [/^(metadata|metadata_dropped|access|preprocessed_configs|user_files|user_scripts|data)\/|^(format_version\.txt|status|uuid)$/, 'metadata']],
  sqlite: [[/-(wal|shm|journal)$/, 'wal'], [/\.db$/, 'data']],
  duckdb: [[/\.wal$/, 'wal'], [/\.tmp(\/|$)/, 'temp'], [/\.duckdb$/, 'data']],
  // LanceDB 0.41 database folder: <table>.lance/{data,_indices,_deletions} = data; _versions (manifests), _transactions.
  lancedb: [[/\/(_versions|_transactions)\//, 'metadata'], [/\/(data|_indices|_deletions)\//, 'data']],
};

const rel = p => path.relative(ROOT, p).split(path.sep).join('/');
const isSafe = n => Number.isSafeInteger(n) && n >= 0;

// One walk of all roots. Throws a coded error for a problem that makes the walk wrong (ENOENT while walking = files
// changed under it; EACCES = unreadable). `print` is the identity of everything it saw (path, type, device, inode,
// size, modification time, link target): two walks with the same print saw the same folder.
const walk = (roots, rules, linkMap) => {
  const seen = new Set();
  const out = { bytes: 0, files: 0, dirs: 0, symlinks: 0, hard_links_counted_once: 0, special: 0, by_kind: {}, linkProblems: [], print: [] };
  const note = (p, s, t, extra = '') => out.print.push(`${p}\t${t}\t${s.dev}:${s.ino}\t${s.size}\t${s.mtimeNs}\t${extra}`);
  const kindOf = r => { for (const [re, k] of rules) if (re.test(r)) return k; return 'other'; };
  const inside = p => roots.some(r => p === r || p.startsWith(r + path.sep));
  const visit = (p, root) => {
    const s = fs.lstatSync(p, { bigint: true });
    const key = `${s.dev}:${s.ino}`;
    if (s.isSymbolicLink()) {
      out.symlinks++;
      const t = fs.readlinkSync(p);
      note(p, s, 'l', t);
      let target = path.isAbsolute(t) ? t : path.resolve(path.dirname(p), t);
      // A link written inside a container names a container path: map it to the host side of the bind mount.
      for (const [from, to] of linkMap) if (target === from || target.startsWith(from + '/')) { target = path.join(to, target.slice(from.length)); break; }
      if (!fs.existsSync(target)) out.linkProblems.push('DANGLING_LINK');
      else if (!inside(path.resolve(target)) && !inside(fs.realpathSync(target))) out.linkProblems.push('EXTERNAL_LINK');
      return;
    }
    if (s.isDirectory()) {
      if (seen.has(key)) return;
      seen.add(key);
      out.dirs++;
      note(p, s, 'd');
      for (const e of fs.readdirSync(p)) visit(path.join(p, e), root);
      return;
    }
    note(p, s, s.isFile() ? 'f' : 's');
    if (!s.isFile()) { out.special++; return; } // a socket or a fifo has no data
    if (seen.has(key)) { out.hard_links_counted_once++; return; }
    seen.add(key);
    const n = Number(s.size);
    const k = kindOf(path.relative(root, p).split(path.sep).join('/'));
    if (!KINDS.includes(k)) throw new Error(`rule gives unknown kind ${k}`);
    out.bytes += n; out.files++;
    const b = (out.by_kind[k] ??= { bytes: 0, files: 0 });
    b.bytes += n; b.files++;
  };
  for (const r of roots) visit(r, r);
  out.print = out.print.sort().join('\n');
  return out;
};

// du of the same roots, in one run: BSD du (macOS) and GNU du count a hard-linked file once per run and do not follow
// symlinks below the roots. 1024-byte units.
const allocated = roots => {
  const out = execFileSync('du', ['-sk', ...roots], { encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'] });
  const lines = out.trim().split('\n');
  if (lines.length !== roots.length) throw Object.assign(new Error('du gave another number of lines than roots'), { code: 'DU_OUTPUT' });
  return lines.reduce((n, l) => n + Number(l.split('\t')[0]), 0) * 1024;
};

// L in the same state as W and A, and from the store as it is at rest (reviews RB4, TB2). A plan gives either
//   named_files: the files a load named after it had closed its store (nothing else writes it later), or
//   mergetree:   [table folders] of a ClickHouse / chDB table: the files of its ACTIVE parts (activeParts), or
//   quickwit:    { metastore, split_dir }: the .split files of the Published splits in the index's metastore.json,
// and the live set is read here, from the stopped store's own metadata, inside the stable walk. A list read from a
// running server before its stop is not used: a merge can publish new files during the stop and keep the old ones.
// A file that is missing or metadata that cannot be read gives null with the reason, never a smaller exact number.
const resolvePublished = p => {
  if (!p?.named_files && !p?.mergetree && !p?.quickwit) return p;
  const { named_files, mergetree, quickwit, ...rest } = p;
  try {
    const names = named_files ?? (mergetree ? filesUnder(mergetree.flatMap(activeParts)) : publishedSplits(quickwit));
    if (!names.length) return { bytes: null, method: rest.method, reason: 'the stopped store names no live file' };
    return { ...rest, ...namedFiles(names), exact: true };
  } catch (e) {
    return { bytes: null, method: rest.method, reason: `a named file, folder or metadata file is missing or unreadable (${e.code ?? e.name})` };
  }
};

// MergeTree (ClickHouse, chDB): a part folder is active unless another part folder of the table contains it, the rule
// ClickHouse applies when it loads a table (MergeTreeData::loadDataParts skips tmp*, detached, format_version.txt;
// the name and `contains` of MergeTreePartInfo, src/Storages/MergeTree/MergeTreePartInfo.{cpp,h} at v26.10.3.7-stable).
// The parts a merge replaced stay on disk after a clean stop (old_parts_lifetime, 480 s): a part that exists is not live.
const MAX_LEVEL = 999_999_999, LEGACY_MAX_LEVEL = 2 ** 32 - 1;
export const activeParts = table => {
  const parts = fs.readdirSync(table, { withFileTypes: true }).filter(e => e.isDirectory() && !e.name.startsWith('tmp')).flatMap(e => {
    const m = /^([^_]+)_(\d+)_(\d+)_(\d+)(?:_(\d+))?$/.exec(e.name); // partition_min_max_level[_mutation]
    return m && +m[2] <= +m[3] ? [{ name: e.name, part: m[1], min: +m[2], max: +m[3], level: +m[4], mutation: +(m[5] ?? 0) }] : [];
  });
  const contains = (a, b) => a.part === b.part && a.min <= b.min && a.max >= b.max && a.level >= b.level && a.mutation >= b.mutation
    && ((a.min === b.min && a.max === b.max) || a.level > b.level || a.level === MAX_LEVEL || a.level === LEGACY_MAX_LEVEL);
  return parts.filter(b => !parts.some(a => a !== b && contains(a, b))).map(p => path.join(table, p.name));
};

// Quickwit's file-backed metastore (v0.9.3): <index>/metastore.json lists every split with its split_state, and a split's
// file is <split dir>/<split_id>.split (quickwit-metastore file_backed/store_operations.rs and
// test-data/file-backed-index/v0.9.expected.json; quickwit-common split_file). It is written (temp file, fsync, rename)
// before a publish returns (local_file_storage.rs). Staged and MarkedForDeletion splits keep their files.
const publishedSplits = ({ metastore, split_dir }) =>
  JSON.parse(fs.readFileSync(metastore, 'utf8')).splits.filter(s => s.split_state === 'Published').map(s => path.join(split_dir, `${s.split_id}.split`));

// published: { bytes, exact: true|false, method, files? } or { bytes: null, reason }. Checked here: never a coerced 0.
const checkPublished = p => {
  if (!p || typeof p !== 'object') throw new Error('published: give { bytes, exact, method } or { bytes: null, reason }');
  if (p.bytes == null) {
    if (!p.reason) throw new Error('published: a null size needs its reason');
    return { bytes: null, exact: null, method: p.method ?? null, reason: p.reason };
  }
  if (!isSafe(p.bytes)) throw new Error(`published: bytes must be a non-negative integer, not ${p.bytes}`);
  if (typeof p.exact !== 'boolean' || !p.method) throw new Error('published: a size needs exact (true = file lengths of the named files, false = an API figure) and its method');
  return { bytes: p.bytes, exact: p.exact, method: p.method, ...(p.files != null ? { files: p.files } : {}), ...(p.cross_check ? { cross_check: p.cross_check } : {}) };
};

// One snapshot of the store's folder(s).
//   phase:     'at-rest' (only through `rest`: load process exited, server stopped), 'after-queries'.
//   roots:     absolute paths: the store of the run root (bench/<engine>/.data/run-XXXXXXXX/store). Nothing of the
//              benchmark (state files, logs, results) may be inside them.
//   rules:     [[RegExp, kind]] for the breakdown (RULES above, or the harness's own).
//   linkMap:   [[container path, host path]] to resolve absolute symlink targets written inside a container.
//   published: L, see checkPublished, or a plan of named files / folders (resolvePublished): measured in the walk.
//   lifecycle: what `rest` checked (load process exited, container stopped).
//   boundary:  what is outside the roots on purpose (a log that goes to stdout, ...).
//   _between:  tests only: called between the first walk and du of each attempt.
// Stability (B6): each attempt walks, runs du, and walks again; the two walks must have seen the same folder (every
// path, inode, size and modification time). A folder that changed is measured again (5 attempts, 1 s apart); one that
// never holds still is UNSTABLE: incomplete, its W and A null. A walk that did not throw is not proof that nothing changed.
const take = ({ phase, roots, rules = [], linkMap = [], published, boundary = '', lifecycle = null, _between = null }) => {
  if (!PHASES.includes(phase)) throw new Error(`phase must be one of ${PHASES}`);
  if (!roots?.length) throw new Error('snapshot: no roots');
  const abs = roots.map(r => path.resolve(r));
  for (const r of abs) {
    if (!fs.existsSync(r)) throw new Error(`snapshot: root ${rel(r)} does not exist (a missing store is an error, not 0 bytes)`);
    if (fs.lstatSync(r).isSymbolicLink()) throw new Error(`snapshot: root ${rel(r)} is a symlink: give the real folder`);
  }
  const problems = [];
  let w = null, a = null, l = null, attempts = 0;
  for (; attempts < 5 && !w && !problems.length; attempts++) {
    if (attempts) execFileSync('sleep', ['1']);
    try {
      const w1 = walk(abs, rules, linkMap);
      _between?.(attempts);
      let a1 = null;
      try { a1 = allocated(abs); } catch { problems.push('DU_FAILED'); }
      const l1 = resolvePublished(published); // L inside the same two equal walks as W and A
      const w2 = walk(abs, rules, linkMap);
      if (w1.print === w2.print) [w, a, l] = [w2, a1, l1];
    } catch (e) {
      if (e.code === 'ENOENT') continue; // a path went away during a walk: the folder changed
      if (e.code === 'EACCES' || e.code === 'EPERM') { problems.push('UNREADABLE'); break; }
      throw e;
    }
  }
  if (!w && !problems.length) problems.push('UNSTABLE');
  if (w) for (const c of new Set(w.linkProblems)) problems.push(c);
  // The live data is a part of the folder: an L over W means the roots miss some of the engine's files (a mount that
  // is not under the root, a path mapped wrong) or the API figure is not what it says.
  const pub = checkPublished(l ?? resolvePublished(published));
  if (w && pub.bytes != null && pub.bytes > w.bytes) problems.push('PUBLISHED_OVER_FOLDER');
  const complete = problems.length === 0;
  const st = fs.statfsSync(abs[0]);
  return {
    phase, at: new Date().toISOString(), roots: abs.map(rel), boundary,
    host: `${os.type()} ${os.release()} ${os.arch()}`, filesystem: { statfs_type: st.type, block_size: st.bsize },
    complete, problems, attempts, ...(lifecycle ? { lifecycle } : {}),
    folder_file_bytes: {
      bytes: complete ? w.bytes : null, files: w?.files ?? null, dirs: w?.dirs ?? null, symlinks: w?.symlinks ?? null,
      hard_links_counted_once: w?.hard_links_counted_once ?? null, special_files: w?.special ?? null, by_kind: w?.by_kind ?? null,
      method: 'sum of st_size of every regular file under the roots, each (dev, inode) once, symlinks not followed (each target checked to be inside the roots); walked twice around du, both walks equal (path, inode, size, mtime)',
    },
    folder_allocated_bytes: { bytes: complete ? a : null, method: `du -sk over all roots in one run (${os.platform()} du; 1024-byte units; hard links once per run; symlinks not followed)` },
    published_file_bytes: pub,
  };
};

// An 'at-rest' snapshot is made only by `rest`, which checks the lifecycle first: a harness cannot write one itself.
export const snapshot = opts => {
  if (opts.phase === 'at-rest') throw new Error("snapshot: an 'at-rest' snapshot is made only by `rest` (it checks that the load process exited and the server stopped)");
  return take(opts);
};

// The lifecycle an at-rest snapshot must show: the load process exited, a server stopped (or no server).
export const atRest = s => s?.phase === 'at-rest' && s.lifecycle?.load_process === 'exited' && ['stopped', 'none'].includes(s.lifecycle?.server);

// The fields of a result file: every snapshot in disk_inventory (the sizes are ONLY there: the headline is the first,
// at-rest snapshot), and the old disk_bytes only as the labelled legacy field. 'after-queries' is an extra observation.
export const diskFields = (snapshots, legacy) => {
  if (!atRest(snapshots?.[0])) throw new Error('diskFields: the first snapshot must be at rest (load process exited, server stopped), made by `rest`');
  if (!snapshots.some(s => s.phase === 'after-queries')) throw new Error('diskFields: the after-queries snapshot is missing');
  if (!legacy || !legacy.note) throw new Error('diskFields: the legacy disk_bytes needs its note (what it counted)');
  const [s] = snapshots;
  return {
    disk_contract: DISK_CONTRACT,
    disk_inventory: { contract: DISK_CONTRACT, headline_phase: s.phase, snapshots },
    disk_bytes: legacy.bytes ?? null,
    disk_bytes_legacy: `LEGACY, not comparable between engines: ${legacy.note}`,
  };
};

// Files named by a manifest (L, exact): the sum of their lengths, each inode once. A named file that is missing is an
// error (never 0). names: absolute paths.
export const namedFiles = names => {
  const seen = new Set();
  let bytes = 0;
  for (const f of names) {
    const s = fs.statSync(f, { bigint: true });
    if (!s.isFile()) throw new Error(`named file ${rel(f)} is not a regular file`);
    const key = `${s.dev}:${s.ino}`;
    if (seen.has(key)) continue;
    seen.add(key);
    bytes += Number(s.size);
  }
  return { bytes, files: seen.size };
};

// Every regular file under some folders (the active part folders of a MergeTree table).
export const filesUnder = dirs => {
  const out = [];
  const go = d => { for (const e of fs.readdirSync(d, { withFileTypes: true })) { const p = path.join(d, e.name); if (e.isDirectory()) go(p); else if (e.isFile()) out.push(p); } };
  for (const d of dirs) go(d);
  return out;
};

// The store of a harness run: <run root>/store, the run root made by its run.sh (bench/lane.sh fair_root_start, with
// mktemp). No harness computes a store path of its own. The state file and the lane record are in the run root, next to
// the store, outside it.
export const variantPaths = harnessDir => {
  const { FAIR_RUN_ROOT: root, FAIR_STORE: store } = process.env;
  const real = p => { try { return fs.realpathSync(p); } catch { return null; } }; // a checkout under a symlink (/var -> /private/var)
  if (!root || store !== path.join(root, 'store') || real(path.dirname(root)) === null || real(path.dirname(root)) !== real(path.join(harnessDir, '.data')))
    throw new Error('FAIR_RUN_ROOT / FAIR_STORE are not a run root of this harness: run it through its run.sh (bench/lane.sh fair_root_start)');
  return { store, state: `${store}.ingest.json`, lane: `${store}.lane.json` };
};

// The rest plan a load writes into its state file (with load_pid: process.pid): what `rest` measures once the load
// process has exited. rules are kept as [regex source, kind].
export const restPlan = ({ roots, rules = [], linkMap = [], published, boundary = '' }) =>
  ({ roots, rules: rules.map(([re, k]) => [re.source, k]), linkMap, published, boundary });

// `rest`: the at-rest snapshot (reviews RB5, TB3). Refuses (exit 3) while the load process (state.load_pid) still runs.
// With a container (an id of this run), `rest` stops it itself: `docker stop -t 300` (the image's stop signal, SIGKILL
// at the end of the 300 s), then records the real outcome: running before the stop, exit code, OOMKilled, Docker's
// error, how long the stop took. A container that still runs, or a Docker that cannot be asked, is refused. Whether the
// outcome is a CLEAN shutdown is decided by the gate (bench/fair-manifest.mjs cleanStop) from this record: a killed,
// crashed or OOM-killed server is never the common at-rest state. Writes the snapshot into the state file as `snap`.
export const STOP_SECONDS = 300;
const dockerCli = args => execFileSync('docker', args, { encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'] }).trim();
export const rest = (stateFile, { container = null, docker = dockerCli } = {}) => {
  const st = JSON.parse(fs.readFileSync(stateFile, 'utf8'));
  if (!Number.isInteger(st.load_pid) || !st.rest) throw new Error(`${stateFile}: no load_pid or rest plan`);
  let alive = true;
  try { process.kill(st.load_pid, 0); } catch (e) { alive = e.code !== 'ESRCH'; }
  if (alive) throw Object.assign(new Error(`the load process ${st.load_pid} still runs: not at rest`), { refused: true });
  let server = { server: 'none' };
  if (container) {
    const state = () => JSON.parse(docker(['inspect', '-f', '{{json .State}}', container]));
    const before = state(), t0 = Date.now();
    if (before.Running) docker(['stop', '-t', String(STOP_SECONDS), container]);
    const stop_ms = Date.now() - t0, after = state();
    if (after.Running !== false) throw Object.assign(new Error(`container ${container} is not stopped: not at rest`), { refused: true });
    server = { server: 'stopped', container, shutdown: { running_before_stop: before.Running === true, exit_code: after.ExitCode,
      oom_killed: after.OOMKilled, error: after.Error ?? '', stop_ms, stop_timeout_s: STOP_SECONDS } };
  }
  const p = st.rest; // a plan of restPlan (rules as sources), or { engine, roots, published } for the Rust and Python harnesses
  const rules = p.rules ? p.rules.map(([src, k]) => [new RegExp(src), k]) : RULES[p.engine];
  if (!rules) throw new Error(`rest plan: no rules and no known engine (${p.engine})`);
  st.snap = take({ phase: 'at-rest', roots: p.roots, rules, linkMap: p.linkMap ?? [], published: p.published, boundary: p.boundary ?? '',
    lifecycle: { load_process: 'exited', load_pid: st.load_pid, ...server } });
  fs.writeFileSync(stateFile, JSON.stringify(st));
  return st.snap;
};

if (process.argv[1] && fs.realpathSync(fileURLToPath(import.meta.url)) === fs.realpathSync(process.argv[1])) {
  const [cmd, ...a] = process.argv.slice(2);
  if (cmd === 'rest') {
    const i = a.indexOf('--container');
    try {
      const s = rest(a[0], { container: i >= 0 ? a[i + 1] : null });
      if (!s.complete) console.error(`rest: snapshot incomplete: ${s.problems}`);
    } catch (e) { console.error(`rest: ${e.message}`); process.exit(e.refused ? 3 : 1); }
  } else if (cmd === 'snapshot') {
    const [engine, phase, pub, ...roots] = a;
    if (!RULES[engine]) throw new Error(`no breakdown rules for ${engine}`);
    process.stdout.write(JSON.stringify(snapshot({ phase, roots, rules: RULES[engine], published: JSON.parse(pub) })));
  } else if (cmd === 'fields') {
    const { snapshots, legacy } = JSON.parse(a[0]);
    process.stdout.write(JSON.stringify(diskFields(snapshots, legacy)));
  } else {
    console.error('usage: node bench/fair-disk.mjs rest <state file> [--container <id>] | snapshot <engine> <phase> <published JSON> <root>... | fields <JSON>');
    process.exit(2);
  }
}
