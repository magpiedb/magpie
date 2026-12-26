// The first match of the rows of the trace list over HTTP/2, old against new:
//   node compare.mjs <old magpie-server> <new magpie-server> [out.json] [--runs=5] [--only=ids160k,loops-ids,loops,worst] [--rtt=20,100] [--q=*hargeback*]
// It makes stores of made-up runs (gen.py), searches in Chromium through ../first-hit/proxy.mjs, and prints the ms from
// the Enter key to the list, to the match in the first 9 rows (a screen) and in every row (medians), and the CPU of
// the server for the search. Exit 1 when a row shows another text in old and new, or the page did not come over h2.
// Needs python3, openssl and Playwright with Chromium (NODE_PATH names its folder).
import { spawn, execFileSync } from 'node:child_process';
import { cpSync, mkdtempSync, openSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { loadavg, tmpdir } from 'node:os';
import { join } from 'node:path';

const { chromium } = createRequire(import.meta.url)('playwright');
const args = process.argv.slice(2).filter((a) => !a.startsWith('--'));
const opt = (k, d) => process.argv.find((a) => a.startsWith(`--${k}=`))?.slice(k.length + 3) ?? d;
const bins = { old: args[0], new: args[1] };
const RUNS = +opt('runs', 5);
const q = opt('q', '*hargeback*');
const here = import.meta.dirname;
const work = mkdtempSync(join(tmpdir(), 'h2-contains-'));
let kids = [];
const median = (l) => [...l].sort((a, b) => a - b)[l.length >> 1];
const load = () => +loadavg()[0].toFixed(1);
const wait = (ms) => new Promise((r) => setTimeout(r, ms));

/** Starts a program; gives the port that `re` finds in what it prints, and the pid. */
function start(cmd, a, re) {
  const p = spawn(cmd, a);
  kids.push(p);
  return new Promise((ok, no) => {
    let log = '';
    for (const s of [p.stdout, p.stderr]) s.on('data', (d) => ((log += d), re.exec(log) && ok([+re.exec(log)[1], p.pid])));
    p.on('exit', () => no(new Error(`${cmd}: ${log}`)));
  });
}
/** The CPU ms of a process until now (user + system; Linux, steps of 10 ms). */
function cpu(pid) {
  const f = readFileSync(`/proc/${pid}/stat`, 'utf8').split(') ')[1].split(' ');
  return (+f[11] + +f[12]) * 10;
}

const browser = await chromium.launch();
async function search(url, pid) {
  const c = await browser.newContext({ ignoreHTTPSErrors: true, viewport: { width: 1400, height: 900 } });
  await c.addInitScript(() => localStorage.setItem('magpie.live', 'off'));
  const p = await c.newPage();
  await p.goto(url);
  await p.waitForSelector('[data-testid=trace-row]');
  await p.waitForTimeout(700);
  let searches = 0;
  const bodies = [];
  p.on('request', (r) => r.url().endsWith('/v1/search') && searches++);
  p.on('response', (r) => r.url().endsWith('/v1/search') && bodies.push(r.body().then((b) => b.length)));
  await p.fill('[data-testid=search]', q);
  await p.evaluate(() => {
    const T = (window.T = {});
    addEventListener('keydown', () => (T.from ??= performance.now()), { capture: true });
    const look = () => {
      const now = performance.now() - T.from;
      const rows = [...document.querySelectorAll('[data-testid=trace-row]')];
      if (T.from && rows.length && !document.querySelector('[role=table]')?.matches('[data-stale]') && document.querySelector('[data-testid=list-subtitle]')?.textContent.includes('match')) {
        T.list ??= now;
        if (rows.slice(0, 9).every((r) => r.querySelector('mark'))) T.first9 ??= now;
        if (rows.every((r) => r.querySelector('mark'))) T.all ??= now;
        if (rows.every((r) => r.children[3].textContent.trim())) T.models ??= now;
      }
      requestAnimationFrame(look);
    };
    look();
  });
  const from = cpu(pid);
  await p.press('[data-testid=search]', 'Enter');
  await p.waitForFunction(() => window.T.all && window.T.models, null, { timeout: 180_000 });
  await p.waitForTimeout(300);
  const t = await p.evaluate(() => ({ ...window.T, proto: performance.getEntriesByType('navigation')[0].nextHopProtocol }));
  const text = JSON.stringify(await p.locator('[data-testid=trace-row]').evaluateAll((l) => l.map((r) => r.innerHTML.replace(/ style="[^"]*"/g, ''))));
  const r = { ...t, cpu: cpu(pid) - from, searches, bytes: (await Promise.all(bodies)).reduce((a, b) => a + b, 0), rows: JSON.parse(text).length, text };
  await c.close();
  return r;
}

const bad = [];
const out = { q, node: process.version, chromium: browser.version(), runs: RUNS, loadBefore: load(), rows: [] };
try {
  const [key, cert] = [join(work, 'k.pem'), join(work, 'c.pem')];
  execFileSync('openssl', ['req', '-x509', '-newkey', 'ec', '-pkeyopt', 'ec_paramgen_curve:prime256v1', '-nodes', '-keyout', key, '-out', cert, '-days', '2', '-subj', '/CN=localhost'], { stdio: 'ignore' });
  for (const kind of opt('only', 'ids160k,loops-ids,loops,worst').split(',')) {
    const data = join(work, 'data.ndjson');
    execFileSync('python3', [join(here, 'gen.py'), kind], { stdio: ['ignore', openSync(data, 'w'), 'inherit'] });
    execFileSync(bins.old, ['import', '--dir', join(work, kind, 'old'), '--format', 'magpie', data], { stdio: 'ignore' });
    rmSync(data);
    cpSync(join(work, kind, 'old'), join(work, kind, 'new'), { recursive: true });
    const servers = {};
    for (const s of ['old', 'new']) servers[s] = await start(bins[s], ['--dir', join(work, kind, s), '--http-addr', '127.0.0.1:0', '--grpc-addr', '127.0.0.1:0'], /Send traces\s+http:\/\/127\.0\.0\.1:(\d+)/);
    // Until both servers rest: the merges after the import are not the cost of a search.
    for (let still = 0; still < 3; ) {
      const a = servers.old[1], b = servers.new[1], c = cpu(a) + cpu(b);
      await wait(1000);
      still = cpu(a) + cpu(b) - c <= 20 ? still + 1 : 0;
    }
    for (const rtt of opt('rtt', '20,100').split(',')) {
      const url = {};
      for (const s of ['old', 'new']) url[s] = `https://127.0.0.1:${(await start(process.execPath, [join(here, '../first-hit/proxy.mjs'), `${servers[s][0]}`, rtt, 'slow', `h2=${key},${cert}`], /^(\d+)\n/))[0]}/`;
      const got = { old: [], new: [] };
      const from = load();
      for (let i = -1; i < RUNS; i++)
        for (const s of i % 2 ? ['new', 'old'] : ['old', 'new']) {
          const r = await search(url[s], servers[s][1]);
          if (r.proto !== 'h2') bad.push(`${kind}: ${r.proto}`);
          if (i >= 0) got[s].push(r); // the first run of each warms the store
        }
      const same = new Set([...got.old, ...got.new].map((r) => r.text)).size === 1;
      if (!same) bad.push(`${kind}, ${rtt} ms: other text`);
      for (const s of ['old', 'new']) {
        const l = got[s];
        const m = (k) => Math.round(median(l.map((r) => r[k])));
        const row = { store: kind, rtt: +rtt, side: s, rows: l[0].rows, searches: l[0].searches, kB: Math.round(m('bytes') / 1000), list: m('list'), first9: m('first9'), all: m('all'), cpuMs: m('cpu'), first9Runs: l.map((r) => Math.round(r.first9)), allRuns: l.map((r) => Math.round(r.all)), cpuRuns: l.map((r) => r.cpu), sameText: same, load: [from, load()] };
        out.rows.push(row);
        console.log(JSON.stringify(row));
      }
    }
    const mine = kids;
    kids = [];
    for (const k of mine) k.kill();
    await wait(500);
    rmSync(join(work, kind), { recursive: true, force: true });
  }
  if (args[2]) writeFileSync(args[2], JSON.stringify(out, null, 1).replace(/\[\s+([^\[\]{}]*?)\s+\]/g, (_, x) => `[${x.replace(/\s+/g, ' ')}]`) + '\n');
} finally {
  await browser.close();
  for (const k of kids) k.kill();
  await wait(500);
  rmSync(work, { recursive: true, force: true });
}
console.log(bad.length ? 'FAIL: ' + bad.join('; ') : 'ok: every row shows the same text in old and new');
process.exit(bad.length ? 1 : 0);
