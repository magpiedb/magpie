// One step of bench/run-fair.sh (ANU-70), in its own process group, with a time limit. It replaces
// `perl -e 'alarm shift; exec @ARGV'`, which sent SIGALRM to the harness's shell only: an engine or a loader that the
// harness started could keep running into the next timed step (bench/FAIR-RUN.md, limits before this change).
//   node bench/fair-step.mjs --seconds <n> --out <file> [--record <steps.ndjson> --step <harness:variant>] [--grace-ms <ms>] -- <command> [args...]
// - The command leads a NEW process group (spawn detached = setsid); its stdout and stderr go to <file>.
// - At the time limit, or at once when this supervisor gets SIGINT/SIGTERM: SIGTERM to the whole group, SIGKILL after
//   the grace time (20 s): a step always ends within that bound (exit 130/143 = interrupted, recorded).
// - When the leader has exited (in any way), a process still in its group (a child left behind) is a failure: the
//   group gets SIGTERM, then SIGKILL, and must be empty after that. Only this group: never a kill by name or pattern.
// - Exit status: the command's own; 124 = time limit; 125 = it left processes behind (they were stopped); 126 = a
//   process of the group could not be stopped (bench/run-fair.sh stops the whole run); 128+n = the leader died of signal n.
// - --record: one JSON line per step (bench/fair-manifest.mjs reads them): the step, times, exit status and a fixed code.
// A process that leaves the group on purpose (setsid) is not seen; no harness of bench/ does that.
import fs from 'node:fs';
import { spawn, execFileSync } from 'node:child_process';
import os from 'node:os';
import { fileURLToPath } from 'node:url';

const sleep = ms => new Promise(r => setTimeout(r, ms));

// A step runs with a CLEAN environment (review RB2): `env -i` plus this list, nothing else. A setting that changes what
// a harness measures (MAGPIE_MASK, CH_URL, PIECES, MAGPIE_BENCH_RUNS, ...) cannot leak in from the shell that started
// the run: what a step may see is named here, and the plan's own settings are the only ones. The tools a step calls
// (cargo, rustup) see the toolchain the runner built with; Docker is the one bench/run-fair.sh froze (review TM1:
// DOCKER_HOST and its TLS and config folder, FAIR_DOCKER_ID); the image and package variables are set by the lane only
// (review TM2: bench/run-fair.sh clears them first).
export const ENV_ALLOW = ['PATH', 'HOME', 'TMPDIR', 'LANG', 'LC_ALL', 'SDKROOT', 'CARGO_TARGET_DIR', 'CARGO_HOME', 'RUSTUP_HOME', 'RUSTUP_TOOLCHAIN',
  'DOCKER_HOST', 'DOCKER_CONFIG', 'DOCKER_CERT_PATH', 'DOCKER_TLS_VERIFY', 'FAIR_DOCKER_ID',
  'RESULTS', 'PRIVATE', 'KEEP_STORES', 'LANE', 'SERVER_MEM', 'SERVER_CPUS', 'POSTGRES_IMAGE', 'GREPTIMEDB_IMAGE', 'LANCEDB_LANE_DIR',
  'FAIR_RUN_ID', 'FAIR_CONFIG_SHA256', 'FAIR_RUNNER', 'FAIR_PREBUILT', 'FAIR_ROOT_REPORT', 'FAIR_PART', 'FAIR_PIECES'];
export const cleanEnv = (env = process.env) => Object.fromEntries(ENV_ALLOW.filter(k => env[k] != null).map(k => [k, env[k]]));

// The pids of a process group, read from ps (this process excluded).
export const groupPids = pgid => execFileSync('ps', ['-A', '-o', 'pid=,pgid='], { encoding: 'utf8' }).split('\n')
  .map(l => l.trim().split(/\s+/).map(Number)).filter(([pid, g]) => g === pgid && pid !== process.pid).map(([pid]) => pid);

const killGroup = (pgid, sig) => { try { process.kill(-pgid, sig); } catch (e) { if (e.code !== 'ESRCH') throw e; } };

// SIGTERM, wait, SIGKILL, wait: true when the group is empty at the end.
const stopGroup = async (pgid, graceMs) => {
  killGroup(pgid, 'SIGTERM');
  for (let t = 0; t < graceMs && groupPids(pgid).length; t += 200) await sleep(200);
  if (groupPids(pgid).length) killGroup(pgid, 'SIGKILL');
  for (let t = 0; t < 10_000 && groupPids(pgid).length; t += 200) await sleep(200);
  return groupPids(pgid).length === 0;
};

export const runStep = async ({ seconds, out, cmd, args, graceMs = 20_000, env = cleanEnv() }) => {
  const fd = fs.openSync(out, 'a');
  const t0 = Date.now();
  const child = spawn(cmd, args, { detached: true, stdio: ['ignore', fd, fd], env });
  fs.closeSync(fd);
  const pgid = child.pid;
  // One stop for the time limit and for an interrupt of this supervisor (review M3): it starts at once, is awaited, and
  // runs once: SIGTERM to the group, the grace time, SIGKILL. A leader that ignores the signal cannot hold the step.
  let timedOut = false, interrupted = null, stopping = null;
  const stop = () => (stopping ??= stopGroup(pgid, graceMs));
  const onSignal = sig => { interrupted ??= sig; stop(); };
  process.on('SIGINT', onSignal);
  process.on('SIGTERM', onSignal);
  const timer = setTimeout(() => { timedOut = true; stop(); }, seconds * 1000);
  const [code, signal] = await new Promise(r => child.on('exit', (c, s) => r([c, s])));
  clearTimeout(timer);
  let clean = stopping ? await stopping : true;
  // The leader is gone; whatever is still in its group was left behind.
  const left = groupPids(pgid);
  if (left.length) clean = (await stopGroup(pgid, graceMs)) && clean;
  process.off('SIGINT', onSignal);
  process.off('SIGTERM', onSignal);
  let exit, why;
  if (!clean) [exit, why] = [126, 'CLEANUP_FAILED'];
  else if (interrupted) [exit, why] = [128 + os.constants.signals[interrupted], 'INTERRUPTED'];
  else if (timedOut) [exit, why] = [124, 'TIMEOUT'];
  else if (left.length) [exit, why] = [125, 'LEFTOVER_PROCESSES'];
  else if (signal) [exit, why] = [128 + (os.constants.signals[signal] ?? 0), `SIGNAL_${signal}`];
  else [exit, why] = [code, code === 0 ? 'OK' : `EXIT_${code}`];
  return { exit, code: why, seconds: (Date.now() - t0) / 1000, started_at: new Date(t0).toISOString(), left_behind: left.length };
};

if (process.argv[1] && fs.realpathSync(fileURLToPath(import.meta.url)) === fs.realpathSync(process.argv[1])) {
  const sep = process.argv.indexOf('--');
  if (sep < 0) { console.error('usage: node bench/fair-step.mjs --seconds <n> --out <file> [--record <file> --step <name>] -- <command> [args...]'); process.exit(2); }
  const opt = {};
  for (let i = 2; i < sep; i += 2) opt[process.argv[i].replace(/^--/, '')] = process.argv[i + 1];
  const [cmd, ...args] = process.argv.slice(sep + 1);
  const r = await runStep({ seconds: Number(opt.seconds), out: opt.out, cmd, args, ...(opt['grace-ms'] ? { graceMs: Number(opt['grace-ms']) } : {}) });
  if (opt.record) {
    const [harness, variant] = (opt.step ?? '').split(':');
    // The reading of the quiet gate that let this step start (bench/fair-quiet.mjs wait -- ...): the manifest refuses a timed
    // step that started at a load of its limit or more, or with no reading (review F1 of 926e036).
    const gate = process.env.FAIR_GATE_LOAD != null ? { load: Number(process.env.FAIR_GATE_LOAD), free: Number(process.env.FAIR_GATE_FREE), max_load: Number(process.env.FAIR_GATE_MAX_LOAD) } : null;
    fs.appendFileSync(opt.record, JSON.stringify({ step: opt.step, harness, variant, run_id: process.env.FAIR_RUN_ID ?? null, gate, ...r }) + '\n');
  }
  if (r.code !== 'OK') console.error(`step ${opt.step ?? cmd}: ${r.code} (exit ${r.exit}) after ${r.seconds} s${r.left_behind ? `, ${r.left_behind} process(es) of its group were left behind and stopped` : ''}`);
  process.exit(r.exit);
}
