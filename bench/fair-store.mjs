// Who owns a store folder (ANU-70, review B2). A harness acquires its store BEFORE it changes any file of it, and a
// store is removed only by the run that owns it. This Mac is shared: a store of another session, live or kept, is
// refused and reported, never deleted.
//   node bench/fair-store.mjs acquire <harness dir> <profile> <variant>   prints the store path (exit 3 = refused)
//   node bench/fair-store.mjs release <store path> | <harness dir> <profile> <variant>   removes it only when this run owns it (exit 3 = refused)
// The store path:
//   - in bench/run-fair.sh (FAIR_RUNNER=1): bench/<engine>/<base>/<run id>/<profile>-<variant>: no two runs share a path;
//   - alone (a harness run by hand): bench/<engine>/<base>/<profile>-<variant>, as before.
//   <base> is index/ for Magpie and Tantivy, .data/ for the others. Next to the store, outside it: <store>.owner.json
//   (run id, pid and start time of the process that holds it), <store>.ingest.json, <store>.lane.json.
// Acquire: a store with no owner record, or whose holder process still runs (same pid and start time), is refused. In a
// fair run an owner record of another run is refused too (the path has the run id, so it is not a leftover of ours).
// Alone, a record whose holder is gone is the leftover of a finished hand run: replaced. run.sh passes its own pid
// (FAIR_STORE_PID=$$): the holder lives as long as the harness.
import fs from 'node:fs';
import path from 'node:path';
import { execFileSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

const RUN = () => process.env.FAIR_RUN_ID || 'solo';
// The start time of a process, as ps prints it: with the pid it names one process (a pid can be reused).
export const startOf = pid => { try { return execFileSync('ps', ['-o', 'lstart=', '-p', String(pid)], { encoding: 'utf8' }).trim() || null; } catch { return null; } };
const alive = o => o && Number.isInteger(o.pid) && o.pid_start != null && startOf(o.pid) === o.pid_start;
export const ownerFile = store => `${store}.owner.json`;
export const readOwner = store => { try { return JSON.parse(fs.readFileSync(ownerFile(store), 'utf8')); } catch (e) { if (e.code === 'ENOENT') return null; throw e; } };

export const storePath = (harnessDir, profile, variant, { runner = process.env.FAIR_RUNNER === '1', run = RUN() } = {}) => {
  if (!/^[A-Za-z0-9_-]+$/.test(profile) || !/^[A-Za-z0-9_.-]+$/.test(variant)) throw new Error(`bad profile or variant: ${profile} ${variant}`);
  const h = path.basename(harnessDir);
  const base = path.join(harnessDir, h === 'magpie' || h === 'tantivy' ? 'index' : '.data');
  return runner ? path.join(base, run, `${profile}-${variant}`) : path.join(base, `${profile}-${variant}`);
};

class Refused extends Error {}

// pid: the process that holds the store for the run (the harness's run.sh); its start time makes the record checkable.
export const acquire = (harnessDir, profile, variant, { pid = process.ppid, ...opt } = {}) => {
  const store = storePath(harnessDir, profile, variant, opt);
  const run = opt.run ?? RUN();
  fs.mkdirSync(path.dirname(store), { recursive: true });
  const lock = `${store}.acquire.lock`;
  try { fs.mkdirSync(lock); } catch (e) { if (e.code === 'EEXIST') throw new Refused(`another acquire of ${store} is under way (${lock})`); throw e; }
  try {
    const owner = readOwner(store);
    const exists = fs.existsSync(store) || ['.ingest.json', '.lane.json'].some(s => fs.existsSync(store + s));
    if (owner) {
      // A live holder that is not this process is never replaced, whatever its run id (two hand runs share 'solo').
      if (owner.pid !== pid && alive(owner)) throw new Refused(`store ${store} is held by run ${owner.run_id} (pid ${owner.pid}, still running): refused, not touched`);
      if (owner.run_id !== run && (opt.runner ?? process.env.FAIR_RUNNER === '1')) throw new Refused(`store ${store} has the owner record of run ${owner.run_id}: refused, not touched`);
    } else if (exists) {
      throw new Refused(`store ${store} exists with no owner record (an older layout or another tool): refused, not touched; remove it by hand if it is yours`);
    }
    // Ours (this run, or the leftover of a finished hand run): the owner record first, then the files.
    const tmp = `${ownerFile(store)}.${process.pid}.tmp`;
    fs.writeFileSync(tmp, JSON.stringify({ run_id: run, pid, pid_start: startOf(pid), at: new Date().toISOString() }));
    fs.renameSync(tmp, ownerFile(store));
    for (const p of [store, `${store}.ingest.json`, `${store}.lane.json`]) fs.rmSync(p, { recursive: true, force: true });
    fs.mkdirSync(store);
    return store;
  } finally {
    fs.rmSync(lock, { recursive: true, force: true });
  }
};

// Removes the store (and its owner record) only when the owner record names this run. Anything else is refused.
export const release = (store, { run = RUN() } = {}) => {
  const owner = readOwner(store);
  if (!owner || owner.run_id !== run) throw new Refused(`store ${store} is not owned by run ${run} (owner: ${owner?.run_id ?? 'none'}): not removed`);
  fs.rmSync(store, { recursive: true, force: true });
  for (const sib of ['.ingest.json', '.lane.json', '.extra.json', '.reimport.json']) fs.rmSync(store + sib, { force: true }); // its state files
  fs.rmSync(ownerFile(store), { force: true });
  const parent = path.dirname(store);
  if (path.basename(parent) === run) try { fs.rmdirSync(parent); } catch {} // the run's folder, when it is empty
};

if (process.argv[1] && fs.realpathSync(process.argv[1]) === fs.realpathSync(fileURLToPath(import.meta.url))) {
  const [cmd, ...a] = process.argv.slice(2);
  try {
    if (cmd === 'acquire') process.stdout.write(acquire(path.resolve(a[0]), a[1], a[2], { pid: Number(process.env.FAIR_STORE_PID || process.ppid) }) + '\n');
    else if (cmd === 'release' && a.length === 3) release(storePath(path.resolve(a[0]), a[1], a[2])); // the store of a step of this run
    else if (cmd === 'release') release(path.resolve(a[0]));
    else { console.error('usage: node bench/fair-store.mjs acquire <harness dir> <profile> <variant> | release <store>'); process.exit(2); }
  } catch (e) {
    console.error(`fair-store: ${e.message}`);
    process.exit(e instanceof Refused ? 3 : 1);
  }
}
