// The quiet gate of bench/run-fair.sh (2026-12-04, Anurag: "the laptop must never hang", it has hung hard under load).
// Before each step (an engine start and a data-set load) the runner waits until the 1-minute load is under the limit
// (FAIR_TIMED_MAX_LOAD, default 2, for a timed run; FAIR_MAX_LOAD, default 12, with FAIR_UNTIMED=1) AND the free memory
// of `memory_pressure` is over FAIR_MIN_FREE percent (default 40). It checks every
// FAIR_QUIET_POLL seconds (default 30) and writes one line per wait. After FAIR_QUIET_MAX_WAIT seconds (default 1800)
// it gives up: exit 3, and the runner stops the run (quit Docker Desktop by hand then: the runner never stops it).
// A value that cannot be read is NOT quiet (fail closed). The wait is between steps, outside every timer.
// For a timed run its limit is Rule 2's (a load under 2), and the manifest checks the reading of each step; for an
// untimed check of answers it is only the no-hang safety gate (a load under 12).
//   node bench/fair-quiet.mjs wait [--log <file>] [--step <name>]   exit 0 = quiet; 3 = not quiet after the max wait
//   node bench/fair-quiet.mjs wait [...] -- <command> [args...]      waits, then runs the command (stdio inherited) and
//       exits with its code; not quiet after the max wait: exit 3 and the command never starts. bench/run-fair.sh runs
//       the gate this way INSIDE a heavy-job slot (FAIR_HEAVY_WRAP), so the load is read again after the slot is taken:
//       a slot can come free minutes after the first check said quiet.
//   node bench/fair-quiet.mjs check                                 prints the reading; exit 0 = quiet now, 1 = not
import fs from 'node:fs';
import os from 'node:os';
import { execFileSync, spawn } from 'node:child_process';
import { fileURLToPath } from 'node:url';

// `sysctl -n vm.loadavg` prints "{ 1.23 4.56 7.89 }": the first number is the 1-minute load.
export const parseLoad = text => {
  const m = /\{\s*([0-9.]+)\s+[0-9.]+\s+[0-9.]+\s*\}/.exec(text ?? '');
  return m ? Number(m[1]) : null;
};
// `memory_pressure` (no option: it only reads) ends with "System-wide memory free percentage: 72%".
export const parseFree = text => {
  const m = /System-wide memory free percentage:\s*(\d+)%/.exec(text ?? '');
  return m ? Number(m[1]) : null;
};
const run = (cmd, args) => { try { return execFileSync(cmd, args, { encoding: 'utf8', stdio: ['ignore', 'pipe', 'ignore'], timeout: 30_000 }); } catch { return null; } };
export const read = () => ({ load: parseLoad(run('sysctl', ['-n', 'vm.loadavg'])), free: parseFree(run('memory_pressure', [])) });

// The defaults. A TIMED run (FAIR_UNTIMED not 1) waits for a 1-minute load under FAIR_TIMED_MAX_LOAD (2: Rule 2, "nothing
// else runs"; review F1 of 926e036: a load under 12 is a busy Mac with 10 cores); an untimed check of answers under
// FAIR_MAX_LOAD (12, the no-hang limit). The manifest refuses a timed run whose limits are not these
// (QUIET_GATE_CHANGED) and a step that started at a load of 2 or more (BUSY_AT_START, from the step record).
export const GATE_DEFAULTS = { max_load: 12, timed_max_load: 2, min_free_pct: 40 };
export const limits = (env = process.env) => ({
  maxLoad: env.FAIR_UNTIMED === '1' ? Number(env.FAIR_MAX_LOAD ?? GATE_DEFAULTS.max_load) : Number(env.FAIR_TIMED_MAX_LOAD ?? GATE_DEFAULTS.timed_max_load),
  minFree: Number(env.FAIR_MIN_FREE ?? GATE_DEFAULTS.min_free_pct),
  pollMs: Number(env.FAIR_QUIET_POLL ?? 30) * 1000, maxWaitMs: Number(env.FAIR_QUIET_MAX_WAIT ?? 1800) * 1000,
});
// Quiet: both values read, load strictly under the limit, free memory strictly over it.
export const isQuiet = ({ load, free }, { maxLoad, minFree }) =>
  Number.isFinite(load) && Number.isFinite(free) && load < maxLoad && free > minFree;
const show = ({ load, free }) => `load ${load ?? 'unreadable'}, free ${free ?? 'unreadable'}%`;

// Waits until quiet. Returns { quiet, waited_ms, checks }. `reader`, `sleep` and `now` are for the tests.
export const waitQuiet = async ({ lim = limits(), reader = read, sleep = ms => new Promise(r => setTimeout(r, ms)), now = Date.now, log = () => {}, step = '' } = {}) => {
  const t0 = now();
  for (let checks = 1; ; checks++) {
    const r = reader();
    const waited = now() - t0;
    if (isQuiet(r, lim)) {
      log(`quiet${step ? ` before ${step}` : ''}: ${show(r)} (limits: load < ${lim.maxLoad}, free > ${lim.minFree}%)${waited ? `, after a wait of ${Math.round(waited / 1000)} s` : ''}`);
      return { quiet: true, waited_ms: waited, checks, reading: r };
    }
    if (waited >= lim.maxWaitMs) {
      log(`NOT QUIET${step ? ` before ${step}` : ''} after ${Math.round(waited / 1000)} s: ${show(r)} (limits: load < ${lim.maxLoad}, free > ${lim.minFree}%): the run stops`);
      return { quiet: false, waited_ms: waited, checks };
    }
    log(`waiting${step ? ` before ${step}` : ''}: ${show(r)} (limits: load < ${lim.maxLoad}, free > ${lim.minFree}%), next check in ${lim.pollMs / 1000} s`);
    await sleep(lim.pollMs);
  }
};

if (process.argv[1] && fs.realpathSync(process.argv[1]) === fs.realpathSync(fileURLToPath(import.meta.url))) {
  const [cmd, ...all] = process.argv.slice(2);
  const sep = all.indexOf('--');
  const rest = sep < 0 ? all : all.slice(0, sep), then = sep < 0 ? [] : all.slice(sep + 1);
  const opt = k => { const i = rest.indexOf(k); return i >= 0 ? rest[i + 1] : undefined; };
  const logFile = opt('--log');
  const log = line => {
    const l = `${new Date().toISOString()} ${line}`;
    console.log(l);
    if (logFile) fs.appendFileSync(logFile, l + '\n');
  };
  if (cmd === 'wait') {
    const lim = limits();
    const r = await waitQuiet({ lim, log, step: opt('--step') ?? '' });
    if (!r.quiet) process.exit(3);
    if (then.length) {
      // The command replaces nothing: it runs as a child with this process's stdio, and its signals and code pass on.
      // It gets the reading that let it start (bench/fair-step.mjs writes it into the step record: `gate`).
      const env = { ...process.env, FAIR_GATE_LOAD: String(r.reading.load), FAIR_GATE_FREE: String(r.reading.free), FAIR_GATE_MAX_LOAD: String(lim.maxLoad) };
      const child = spawn(then[0], then.slice(1), { stdio: 'inherit', env });
      for (const sig of ['SIGINT', 'SIGTERM', 'SIGHUP']) process.on(sig, () => child.kill(sig));
      child.on('exit', (code, sig) => process.exit(code ?? 128 + (sig ? (os.constants.signals[sig] ?? 0) : 0)));
    }
  } else if (cmd === 'check') {
    const r = read();
    const q = isQuiet(r, limits());
    console.log(`${q ? 'quiet' : 'NOT quiet'}: ${show(r)}`);
    process.exitCode = q ? 0 : 1;
  } else { console.error('usage: node bench/fair-quiet.mjs wait [--log <file>] [--step <name>] | check'); process.exit(2); }
}
