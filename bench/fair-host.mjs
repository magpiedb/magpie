// The facts of the machine a fair run needs, on macOS and on Linux (2026-12-05: the race also runs on one EC2 machine).
// Fail closed: a value that cannot be read is null, and a check with no proof says no.
//   power:   macOS: `pmset -g batt` says AC Power. Linux: no battery: /sys/class/power_supply must be readable and no
//            supply of it may be of type Battery (a laptop); a server or a cloud machine has none.
//   load:    the 1-, 5- and 15-minute load. macOS: `sysctl -n vm.loadavg` ("{ 1.23 4.56 7.89 }"); Linux: /proc/loadavg.
//   free:    the free memory in percent. macOS: `memory_pressure` ("System-wide memory free percentage: 72%");
//            Linux: MemAvailable / MemTotal of /proc/meminfo.
//   machine: what the machine is, for the manifest. macOS: `sysctl -n hw.model`; Linux: the EC2 instance type (IMDSv2,
//            1 s), else the DMI product name.
// Every function takes { platform, sys, proc } for the tests (the default: this machine).
//   node bench/fair-host.mjs power      exit 0 = allowed, 1 = not (the reason on stderr)
//   node bench/fair-host.mjs load       prints "1.23 4.56 7.89" (or "unreadable")
//   node bench/fair-host.mjs machine    prints a JSON object
import fs from 'node:fs';
import path from 'node:path';
import { execFileSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

const run = (cmd, args, timeout = 30_000) => { try { return execFileSync(cmd, args, { encoding: 'utf8', stdio: ['ignore', 'pipe', 'ignore'], timeout }); } catch { return null; } };
const readText = p => { try { return fs.readFileSync(p, 'utf8'); } catch { return null; } };
const host = (o = {}) => ({ platform: o.platform ?? process.platform, sys: o.sys ?? '/sys', proc: o.proc ?? '/proc' });

// "{ 1.23 4.56 7.89 }" (macOS sysctl) or "1.23 4.56 7.89 2/345 6789" (Linux /proc/loadavg): the three loads, or null.
export const parseLoads = text => {
  const m = /^\s*\{?\s*([0-9.]+)\s+([0-9.]+)\s+([0-9.]+)/.exec(text ?? '');
  return m ? [Number(m[1]), Number(m[2]), Number(m[3])] : null;
};
// MemAvailable / MemTotal of /proc/meminfo in percent (whole), or null.
export const parseMeminfo = text => {
  const kb = k => Number(new RegExp(`^${k}:\\s+(\\d+) kB$`, 'm').exec(text ?? '')?.[1]);
  const total = kb('MemTotal'), avail = kb('MemAvailable');
  return total > 0 && Number.isFinite(avail) ? Math.floor((avail / total) * 100) : null;
};
// "System-wide memory free percentage: 72%" of macOS memory_pressure, or null.
export const parseMemoryPressure = text => {
  const m = /System-wide memory free percentage:\s*(\d+)%/.exec(text ?? '');
  return m ? Number(m[1]) : null;
};

export const loads = o => {
  const h = host(o);
  return h.platform === 'darwin' ? parseLoads(run('sysctl', ['-n', 'vm.loadavg'])) : parseLoads(readText(path.join(h.proc, 'loadavg')));
};
export const freePct = o => {
  const h = host(o);
  return h.platform === 'darwin' ? parseMemoryPressure(run('memory_pressure', [])) : parseMeminfo(readText(path.join(h.proc, 'meminfo')));
};

// { ok, why }: may a timed run start on this machine's power?
export const power = o => {
  const h = host(o);
  if (h.platform === 'darwin') {
    const t = run('pmset', ['-g', 'batt']);
    return t == null ? { ok: false, why: 'pmset -g batt gave no answer' } : /AC Power/.test(t) ? { ok: true, why: 'AC Power (pmset)' } : { ok: false, why: 'not on AC power (pmset -g batt)' };
  }
  if (h.platform === 'linux') {
    const dir = path.join(h.sys, 'class', 'power_supply');
    let names;
    try { names = fs.readdirSync(dir); } catch { return { ok: false, why: `${dir} cannot be read: no proof that this machine has no battery` }; }
    const batteries = names.filter(n => (readText(path.join(dir, n, 'type')) ?? '').trim() === 'Battery');
    return batteries.length ? { ok: false, why: `a battery (${batteries.join(', ')}): a laptop; a timed run needs a machine with no battery` }
      : { ok: true, why: `no battery (${dir}: ${names.length ? names.join(', ') : 'empty'})` };
  }
  return { ok: false, why: `platform ${h.platform} is not known to this check` };
};

export const machine = o => {
  const h = host(o);
  if (h.platform === 'darwin') return { platform: 'darwin', model: (run('sysctl', ['-n', 'hw.model']) ?? '').trim() || null };
  const token = run('curl', ['-s', '-m', '1', '-X', 'PUT', 'http://169.254.169.254/latest/api/token', '-H', 'X-aws-ec2-metadata-token-ttl-seconds: 60'], 3000);
  const type = token ? (run('curl', ['-s', '-m', '1', '-H', `X-aws-ec2-metadata-token: ${token}`, 'http://169.254.169.254/latest/meta-data/instance-type'], 3000) ?? '').trim() : '';
  return { platform: h.platform, ec2_instance_type: /^[a-z0-9]+\.[a-z0-9]+$/.test(type) ? type : null,
    dmi_product: (readText(path.join(h.sys, 'devices', 'virtual', 'dmi', 'id', 'product_name')) ?? '').trim() || null };
};

if (process.argv[1] && fs.realpathSync(process.argv[1]) === fs.realpathSync(fileURLToPath(import.meta.url))) {
  const cmd = process.argv[2];
  if (cmd === 'power') { const p = power(); console.error(p.why); process.exitCode = p.ok ? 0 : 1; }
  else if (cmd === 'load') console.log(loads()?.map(x => x.toFixed(2)).join(' ') ?? 'unreadable');
  else if (cmd === 'machine') console.log(JSON.stringify(machine()));
  else { console.error('usage: node bench/fair-host.mjs power|load|machine'); process.exit(2); }
}
