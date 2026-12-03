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
// One state for every engine (review RB5): the headline snapshot is 'at-rest': the load process has EXITED and a server
// container is STOPPED (gracefully), and only then is the folder measured, by a separate process (`rest` below) that
// checks both before it measures. The load writes a rest plan (restPlan) into its state file instead of measuring.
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

// fair-disk-3 (review of 3d3475f): the headline is 'at-rest' (RB5), L is resolved in the same stable walk as W and A
// (RB4), and the sizes live only in the snapshot (no top-level copies that could differ, RB3).
export const DISK_CONTRACT = 'fair-disk-3';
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

// L in the same state as W and A (review RB4): a plan names the files (named_files: every named file must exist) or the
// folders (files_under, with the catalog's byte count as a floor), and they are measured inside the stable walk. A file
// that is missing or a sum below the catalog gives null with the reason, never a smaller exact number.
const resolvePublished = p => {
  if (!p?.named_files && !p?.files_under) return p;
  const { named_files, files_under, catalog_bytes, ...rest } = p;
  try {
    const got = namedFiles(named_files ?? filesUnder(files_under));
    if (catalog_bytes != null && got.bytes < catalog_bytes) return { bytes: null, method: rest.method, reason: `the files (${got.bytes} bytes) are less than the catalog says (${catalog_bytes})` };
    return { ...rest, ...got, exact: true, ...(catalog_bytes != null ? { cross_check: { ...rest.cross_check, catalog_bytes } } : {}) };
  } catch (e) {
    return { bytes: null, method: rest.method, reason: `a named file or folder is missing or unreadable (${e.code ?? 'error'})` };
  }
};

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

// Every regular file under some folders (L of an engine whose manifest names folders, as ClickHouse active parts).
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
  if (!root || store !== path.join(root, 'store') || path.dirname(path.resolve(root)) !== path.join(path.resolve(harnessDir), '.data'))
    throw new Error('FAIR_RUN_ROOT / FAIR_STORE are not a run root of this harness: run it through its run.sh (bench/lane.sh fair_root_start)');
  return { store, state: `${store}.ingest.json`, lane: `${store}.lane.json` };
};

// The rest plan a load writes into its state file (with load_pid: process.pid): what `rest` measures once the load
// process has exited. rules are kept as [regex source, kind].
export const restPlan = ({ roots, rules = [], linkMap = [], published, boundary = '' }) =>
  ({ roots, rules: rules.map(([re, k]) => [re.source, k]), linkMap, published, boundary });

// `rest`: the at-rest snapshot (review RB5). Refuses (exit 3) while the load process (state.load_pid) still runs, or
// while the given container (an id of this run) is not stopped. Writes the snapshot into the state file as `snap`.
export const rest = (stateFile, { container = null, inspect = id => execFileSync('docker', ['inspect', '-f', '{{.State.Running}}', id], { encoding: 'utf8' }).trim() } = {}) => {
  const st = JSON.parse(fs.readFileSync(stateFile, 'utf8'));
  if (!Number.isInteger(st.load_pid) || !st.rest) throw new Error(`${stateFile}: no load_pid or rest plan`);
  let alive = true;
  try { process.kill(st.load_pid, 0); } catch (e) { alive = e.code !== 'ESRCH'; }
  if (alive) throw Object.assign(new Error(`the load process ${st.load_pid} still runs: not at rest`), { refused: true });
  if (container && inspect(container) !== 'false') throw Object.assign(new Error(`container ${container} is not stopped: not at rest`), { refused: true });
  const p = st.rest; // a plan of restPlan (rules as sources), or { engine, roots, published } for the Rust and Python harnesses
  const rules = p.rules ? p.rules.map(([src, k]) => [new RegExp(src), k]) : RULES[p.engine];
  if (!rules) throw new Error(`rest plan: no rules and no known engine (${p.engine})`);
  st.snap = take({ phase: 'at-rest', roots: p.roots, rules, linkMap: p.linkMap ?? [], published: p.published, boundary: p.boundary ?? '',
    lifecycle: { load_process: 'exited', load_pid: st.load_pid, server: container ? 'stopped' : 'none', ...(container ? { container } : {}) } });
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
