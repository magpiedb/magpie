// The first match of the rows of the trace list, old against new:
//   node compare.mjs <old> <new> [out.json] [--runs=5] [--text] [--only=short,loops,long] [--net=http/2] [--shot=file.png]
// <old>, <new>: a magpie-server, or `<magpie-server>,<folder>` to serve the viewer of a built folder over it.
// It makes stores of made-up runs (gen.py), searches in Chromium, and prints for each network the requests and the ms
// from the Enter key to: the list, the match in the first 9 rows (a screen), the match in every row (medians).
// --text: only the check that every row shows the same text in old and new, for many searches; exit 1 if not.
// Needs python3, openssl and Playwright with Chromium (NODE_PATH names its folder). About 1 minute for each run.
import { spawn, execFileSync } from 'node:child_process';
import { cpSync, existsSync, mkdtempSync, openSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { cpus, loadavg, tmpdir } from 'node:os';
import { join } from 'node:path';

const { chromium } = createRequire(import.meta.url)('playwright');
const args = process.argv.slice(2).filter((a) => !a.startsWith('--'));
const opt = (k, d) => process.argv.find((a) => a.startsWith(`--${k}=`))?.slice(k.length + 3) ?? d;
const sides = { old: args[0].split(','), new: args[1].split(',') };
const RUNS = +opt('runs', 5);
const here = import.meta.dirname;
const work = mkdtempSync(join(tmpdir(), 'first-hit-'));
const kids = [];
const median = (l) => [...l].sort((a, b) => a - b)[l.length >> 1];

/** Starts a program and gives the port that `re` finds in what it prints. */
function start(cmd, a, re) {
  const p = spawn(cmd, a);
  kids.push(p);
  return new Promise((ok, no) => {
    let log = '';
    for (const s of [p.stdout, p.stderr]) s.on('data', (d) => ((log += d), re.exec(log) && ok(+re.exec(log)[1])));
    p.on('exit', () => no(new Error(`${cmd}: ${log}`)));
  });
}
const proxy = (...a) => start(process.execPath, [join(here, 'proxy.mjs'), ...a.map(String)], /^(\d+)\n/);
async function store(kind) {
  const data = join(work, kind + '.ndjson');
  execFileSync('python3', [join(here, 'gen.py'), kind], { stdio: ['ignore', openSync(data, 'w'), 'inherit'] });
  execFileSync(sides.old[0], ['import', '--dir', join(work, kind, 'old'), '--format', 'magpie', data], { stdio: 'ignore' });
  cpSync(join(work, kind, 'old'), join(work, kind, 'new'), { recursive: true });
  const ports = {};
  for (const s of ['old', 'new']) ports[s] = await start(sides[s][0], ['--dir', join(work, kind, s), '--http-addr', '127.0.0.1:0', '--grpc-addr', '127.0.0.1:0'], /Send traces\s+http:\/\/127\.0\.0\.1:(\d+)/);
  return ports;
}

const TYPES = { js: 'text/javascript', css: 'text/css', html: 'text/html', svg: 'image/svg+xml', woff2: 'font/woff2' };
const browser = await chromium.launch();
async function open(side, url, scale = 1) {
  const c = await browser.newContext({ ignoreHTTPSErrors: true, viewport: { width: 1400, height: 900 }, deviceScaleFactor: scale });
  await c.addInitScript(() => localStorage.setItem('magpie.live', 'off'));
  const p = await c.newPage();
  p.on('pageerror', (e) => bad.push(String(e)));
  const dist = sides[side][1];
  if (dist)
    await p.route((u) => u.pathname === '/' || u.pathname.startsWith('/ui/'), (r) => {
      const path = new URL(r.request().url()).pathname.replace(/^\/$/, '/index.html');
      const f = join(dist, path);
      return existsSync(f) ? r.fulfill({ body: readFileSync(f), contentType: TYPES[f.split('.').pop()] ?? 'text/plain' }) : r.abort();
    });
  p.sent = { all: 0, search: 0, span: 0 };
  p.on('request', (r) => {
    const { pathname } = new URL(r.url());
    if (!pathname.startsWith('/v1/')) return;
    p.sent.all++;
    if (pathname === '/v1/search') p.sent.search++;
    if (pathname.includes('/spans/')) p.sent.span++;
  });
  await p.goto(url);
  await p.waitForSelector('[data-testid=trace-row]');
  return p;
}
const texts = (p) => p.locator('[data-testid=trace-row]').evaluateAll((l) => l.map((r) => r.innerHTML.replace(/ style="[^"]*"/g, '')));

/** One search in a page that shows the list: the ms from Enter. */
async function search(side, url, q) {
  const p = await open(side, url);
  await p.waitForTimeout(600);
  p.sent = { all: 0, search: 0, span: 0 };
  await p.fill('[data-testid=search]', q);
  await p.evaluate(() => {
    const T = (window.T = {});
    addEventListener('keydown', () => (T.from ??= performance.now()), { capture: true });
    const look = () => {
      const now = performance.now() - T.from;
      const rows = [...document.querySelectorAll('[data-testid=trace-row]')];
      const table = document.querySelector('[role=table]');
      if (T.from && rows.length && !table?.matches('[data-stale]') && document.querySelector('[data-testid=list-subtitle]')?.textContent.includes('match')) {
        T.list ??= now;
        if (rows.slice(0, 9).every((r) => r.querySelector('mark'))) T.first9 ??= now;
        if (rows.every((r) => r.querySelector('mark'))) T.all ??= now;
        if (rows.every((r) => r.children[3].textContent.trim())) T.models ??= now;
      }
      requestAnimationFrame(look);
    };
    look();
  });
  await p.press('[data-testid=search]', 'Enter');
  await p.waitForFunction(() => window.T.all && window.T.models, null, { timeout: 30_000 });
  const t = await p.evaluate(() => window.T);
  await p.waitForTimeout(200);
  const r = { ...t, sent: p.sent, text: JSON.stringify(await texts(p)) };
  await p.context().close();
  return r;
}

const bad = [];
const out = { node: process.version, chromium: browser.version(), cpus: cpus().length, runs: RUNS, loadBefore: loadavg()[0], rows: [] };
try {
  if (process.argv.includes('--text')) {
    const CASES = {
      mixed: ['refund', 'refu*', '*fund*', '"refund policy"', 'kettle refund', 'gpt-4', 'gpt', 'Müller', 'window user:u4', 'kettle service:s0', 'dispute tag:g1', 'dispute is:error', 'refund kind:tool_call', 'refund model:model-a', 'policy name:"run 3"', 'kettle session:none'],
      short: ['chargeback', '"chargeback dispute" user:u4'],
      loops: ['"chargeback dispute"', 'chargeback model:model-a'],
      long: ['"chargeback dispute"'],
    };
    for (const [kind, qs] of Object.entries(CASES)) {
      const ports = await store(kind);
      for (const q of qs) {
        const got = {};
        for (const s of ['old', 'new']) {
          const p = await open(s, `http://127.0.0.1:${ports[s]}/#/?q=${encodeURIComponent(q)}`).catch(() => null);
          if (!p) {
            got[s] = { rows: 0, sent: {}, text: '' };
            continue;
          }
          await p.waitForTimeout(700);
          // Two pages: the rows of the second page ask in a tick of their own.
          const more = p.getByRole('button', { name: /more/i });
          if (await more.count()) {
            await more.first().click();
            await p.waitForTimeout(900);
          }
          const t = await texts(p);
          got[s] = { rows: t.length, marked: t.filter((x) => x.includes('<mark')).length, sent: p.sent, text: JSON.stringify(t) };
          await p.context().close();
        }
        const same = got.old.text === got.new.text;
        if (!same) bad.push(`${kind} ${q}: other text`);
        const row = { store: kind, q, rows: got.old.rows, marked: got.old.marked, searches: [got.old.sent.search, got.new.sent.search], same };
        out.rows.push(row);
        console.log(JSON.stringify(row));
      }
    }
  } else {
    const [key, cert] = [join(work, 'k.pem'), join(work, 'c.pem')];
    execFileSync('openssl', ['req', '-x509', '-newkey', 'ec', '-pkeyopt', 'ec_paramgen_curve:prime256v1', '-nodes', '-keyout', key, '-out', cert, '-days', '2', '-subj', '/CN=localhost'], { stdio: 'ignore' });
    const NETS = {
      'http/1.1, loopback': [],
      'http/1.1, 100 ms': [100, 'slow'],
      'http/2, 20 ms': [20, 'slow', `h2=${key},${cert}`],
      'http/2, 100 ms': [100, 'slow', `h2=${key},${cert}`],
    };
    for (const kind of opt('only', 'short,loops,long').split(',')) {
      const ports = await store(kind);
      for (const [name, how] of Object.entries(NETS).filter(([n]) => n.includes(opt('net', '')))) {
        const url = {};
        for (const s of ['old', 'new']) url[s] = how.length ? `http${how[2] ? 's' : ''}://127.0.0.1:${await proxy(ports[s], ...how)}/` : `http://127.0.0.1:${ports[s]}/`;
        const got = { old: [], new: [] };
        for (let i = -1; i < RUNS; i++)
          for (const s of i % 2 ? ['new', 'old'] : ['old', 'new']) {
            const r = await search(s, url[s], '"chargeback dispute"');
            if (i >= 0) got[s].push(r); // the first run of each warms the store
          }
        if (new Set([...got.old, ...got.new].map((r) => r.text)).size !== 1) bad.push(`${kind}, ${name}: other text`);
        for (const s of ['old', 'new']) {
          const l = got[s];
          const row = { store: kind, net: name, side: s, requests: l[0].sent, ...Object.fromEntries(['list', 'first9', 'all', 'models'].map((k) => [k, Math.round(median(l.map((r) => r[k])))])), first9Runs: l.map((r) => Math.round(r.first9)), allRuns: l.map((r) => Math.round(r.all)) };
          out.rows.push(row);
          console.log(JSON.stringify(row));
        }
      }
    }
    if (opt('shot')) {
      const ports = await store('mixed');
      const p = await open('new', `http://127.0.0.1:${ports.new}/#/?q=dispute`, 2);
      await p.waitForTimeout(1000);
      await p.screenshot({ path: opt('shot') });
    }
  }
  out.loadAfter = loadavg()[0];
  if (args[2]) writeFileSync(args[2], JSON.stringify(out, null, 1) + '\n');
} finally {
  await browser.close();
  for (const k of kids) k.kill();
  await new Promise((r) => setTimeout(r, 500));
  rmSync(work, { recursive: true, force: true });
}
console.log(bad.length ? 'FAIL: ' + bad.join('; ') : 'ok: every row shows the same text in old and new');
process.exit(bad.length ? 1 : 0);
