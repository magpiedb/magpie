// One step of bench/run-fair.sh (ANU-70), in its own process group, with a time limit. It replaces
// `perl -e 'alarm shift; exec @ARGV'`, which sent SIGALRM to the harness's shell only: an engine or a loader that the
// harness started could keep running into the next timed step (bench/FAIR-RUN.md, limits before this change).
//   node bench/fair-step.mjs --seconds <n> --out <file> [--record <steps.ndjson> --step <harness:variant>] -- <command> [args...]
// - The command leads a NEW process group (spawn detached = setsid); its stdout and stderr go to <file>.
// - At the time limit: SIGTERM to the whole group, SIGKILL 20 s later.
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

export const runStep = async ({ seconds, out, cmd, args, graceMs = 20_000 }) => {
  const fd = fs.openSync(out, 'a');
  const t0 = Date.now();
  const child = spawn(cmd, args, { detached: true, stdio: ['ignore', fd, fd] });
  fs.closeSync(fd);
  const pgid = child.pid;
  let timedOut = false, stopped = false;
  const onSignal = sig => { stopped = true; killGroup(pgid, sig); };
  process.on('SIGINT', onSignal);
  process.on('SIGTERM', onSignal);
  const timer = setTimeout(async () => { timedOut = true; await stopGroup(pgid, graceMs); }, seconds * 1000);
  const [code, signal] = await new Promise(r => child.on('exit', (c, s) => r([c, s])));
  clearTimeout(timer);
  // The leader is gone; whatever is still in its group was left behind.
  const left = groupPids(pgid);
  let clean = true;
  if (left.length) clean = await stopGroup(pgid, graceMs);
  process.off('SIGINT', onSignal);
  process.off('SIGTERM', onSignal);
  let exit, why;
  if (!clean) [exit, why] = [126, 'CLEANUP_FAILED'];
  else if (timedOut) [exit, why] = [124, 'TIMEOUT'];
  else if (left.length) [exit, why] = [125, 'LEFTOVER_PROCESSES'];
  else if (signal) [exit, why] = [128 + (os.constants.signals[signal] ?? 0), stopped ? 'INTERRUPTED' : `SIGNAL_${signal}`];
  else [exit, why] = [code, code === 0 ? 'OK' : `EXIT_${code}`];
  return { exit, code: why, seconds: (Date.now() - t0) / 1000, started_at: new Date(t0).toISOString(), left_behind: left.length };
};

if (process.argv[1] && fs.realpathSync(fileURLToPath(import.meta.url)) === fs.realpathSync(process.argv[1])) {
  const sep = process.argv.indexOf('--');
  if (sep < 0) { console.error('usage: node bench/fair-step.mjs --seconds <n> --out <file> [--record <file> --step <name>] -- <command> [args...]'); process.exit(2); }
  const opt = {};
  for (let i = 2; i < sep; i += 2) opt[process.argv[i].replace(/^--/, '')] = process.argv[i + 1];
  const [cmd, ...args] = process.argv.slice(sep + 1);
  const r = await runStep({ seconds: Number(opt.seconds), out: opt.out, cmd, args });
  if (opt.record) {
    const [harness, variant] = (opt.step ?? '').split(':');
    fs.appendFileSync(opt.record, JSON.stringify({ step: opt.step, harness, variant, run_id: process.env.FAIR_RUN_ID ?? null, ...r }) + '\n');
  }
  if (r.code !== 'OK') console.error(`step ${opt.step ?? cmd}: ${r.code} (exit ${r.exit}) after ${r.seconds} s${r.left_behind ? `, ${r.left_behind} process(es) of its group were left behind and stopped` : ''}`);
  process.exit(r.exit);
}
