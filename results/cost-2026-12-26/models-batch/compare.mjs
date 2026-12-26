// The model column, old against new: node compare.mjs <old magpie-server> <new magpie-server> [out.json] [--runs=3]
// Needs python3 and Playwright with Chromium (NODE_PATH may name its folder). It makes a store of synthetic spans,
// gives each binary a copy, and opens the pages of both in turn. For each page: the /v1/aggregate requests, the bytes
// they send and receive, the time from the first one to the last answer, and the models of every row, which must be
// equal in old and new (exit 1 if not). Then the live list for 20 s with one new trace a second.
import { spawn, spawnSync } from 'node:child_process';
import { cpSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import net from 'node:net';
import { cpus, tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const { chromium } = createRequire(import.meta.url)('playwright');
const args = process.argv.slice(2).filter((a) => !a.startsWith('--'));
const [oldBin, newBin, outFile] = args;
const RUNS = +(process.argv.find((a) => a.startsWith('--runs='))?.slice(7) ?? 3);
const RTT = 50;
const here = dirname(fileURLToPath(import.meta.url));
const work = mkdtempSync(join(tmpdir(), 'models-batch-'));
const kids = [];
const wait = (ms) => new Promise((r) => setTimeout(r, ms));
const median = (l) => [...l].sort((a, b) => a - b)[l.length >> 1];

function run(cmd, a) {
  const r = spawnSync(cmd, a, { encoding: 'utf8' });
  if (r.status !== 0) throw new Error(`${cmd} ${a.join(' ')}: ${r.stderr}`);
}
async function start(bin, dir) {
  const p = spawn(bin, ['--dir', dir, '--http-addr', '127.0.0.1:0', '--grpc-addr', '127.0.0.1:0']);
  kids.push(p);
  let log = '';
  for (const s of [p.stdout, p.stderr]) s.on('data', (d) => (log += d));
  for (let i = 0; i < 200; i++) {
    const m = /Send traces\s+http:\/\/127\.0\.0\.1:(\d+)/.exec(log);
    if (m) return +m[1];
    await wait(50);
  }
  throw new Error('no start message: ' + log);
}
/** A TCP proxy that holds each direction for half of `RTT`. */
function far(port) {
  const pipe = (a, b) => {
    a.on('data', (d) => setTimeout(() => b.writable && b.write(d), RTT / 2));
    a.on('close', () => setTimeout(() => b.destroy(), RTT / 2));
    a.on('error', () => {});
  };
  return new Promise((ok) => {
    const s = net.createServer((c) => {
      const t = net.connect(port, '127.0.0.1');
      c.setNoDelay();
      t.setNoDelay();
      pipe(c, t);
      pipe(t, c);
    });
    s.unref();
    s.listen(0, '127.0.0.1', () => ok(s.address().port));
  });
}

let sentTraces = 0;
async function send(port) {
  const id = (Date.now().toString(16) + (sentTraces++).toString(16)).padStart(32, 'a');
  const t = BigInt(Date.now()) * 1000000n;
  const a = (key, stringValue) => ({ key, value: { stringValue } });
  const span = (spanId, more) => ({ traceId: id, spanId, kind: 1, startTimeUnixNano: '' + t, endTimeUnixNano: '' + (t + 1000000n), status: { code: 1 }, ...more });
  const spans = [
    span('aaaaaaaaaaaaaaa1', { name: 'invoke_agent live', attributes: [a('gen_ai.operation.name', 'invoke_agent')] }),
    span('aaaaaaaaaaaaaaa2', { parentSpanId: 'aaaaaaaaaaaaaaa1', name: 'chat', attributes: [a('gen_ai.operation.name', 'chat'), a('gen_ai.request.model', 'live-model')] }),
  ];
  const r = await fetch(`http://127.0.0.1:${port}/v1/traces`, { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ resourceSpans: [{ scopeSpans: [{ spans }] }] }) });
  if (!r.ok) throw new Error('send: ' + r.status);
}

const browser = await chromium.launch();
async function open(port, page, live) {
  const c = await browser.newContext({ viewport: { width: 1400, height: 1000 } });
  await c.addInitScript((v) => localStorage.setItem('magpie.live', v), live ? 'on' : 'off');
  const p = await c.newPage();
  p.asks = [];
  p.errors = [];
  p.on('pageerror', (e) => p.errors.push(String(e)));
  p.on('requestfinished', async (q) => {
    if (!q.url().endsWith('/v1/aggregate')) return;
    const x = { ids: JSON.parse(q.postData()).filter.or?.length ?? 1 };
    p.asks.push(x);
    const t = q.timing();
    x.from = t.startTime;
    x.to = t.startTime + t.responseEnd;
    const s = await q.sizes();
    x.up = s.requestHeadersSize + s.requestBodySize;
    x.down = s.responseHeadersSize + s.responseBodySize;
  });
  await p.goto(`http://127.0.0.1:${port}/#${page}`);
  await p.waitForSelector('[data-testid=trace-row]');
  return p;
}
/** The models of every row: the title has them all; else the cell's text (the dash; a blank cell is a missing answer). */
const cells = (p) => p.evaluate(() => [...document.querySelectorAll('[data-testid=trace-row]')].map((r) => [r.getAttribute('href'), r.children[3].getAttribute('title') ?? r.children[3].textContent]));
async function ready(p) {
  await p.waitForFunction(() => [...document.querySelectorAll('[data-testid=trace-row]')].every((r) => r.children[3].textContent.trim()), null, { timeout: 60000 });
  await p.waitForTimeout(150);
}
const sum = (l, k) => l.reduce((n, x) => n + x[k], 0);

let bad = 0;
try {
  const data = join(work, 'spans.ndjson');
  run('python3', [join(here, 'gen.py'), data]);
  run(oldBin, ['import', '--dir', join(work, 'old'), '--format', 'magpie', data]);
  cpSync(join(work, 'old'), join(work, 'new'), { recursive: true });
  const port = { old: await start(oldBin, join(work, 'old')), new: await start(newBin, join(work, 'new')) };
  const slow = { old: await far(port.old), new: await far(port.new) };
  const out = { node: process.version, chromium: browser.version(), cpus: cpus().length, runs: RUNS, pages: [], live: [] };
  for (const [net_, ports] of [['loopback', port], [`${RTT} ms round trip`, slow]])
    for (const page of ['/', '/session/big', '/session/mid', '/session/many']) {
      const got = { old: [], new: [] };
      const text = {};
      for (let i = 0; i < RUNS; i++)
        for (const side of i % 2 ? ['new', 'old'] : ['old', 'new']) {
          const p = await open(ports[side], page, false);
          await ready(p);
          text[side] = await cells(p);
          if (p.errors.length) throw new Error(p.errors.join());
          got[side].push({ requests: p.asks.length, mostIds: Math.max(...p.asks.map((x) => x.ids)), up: sum(p.asks, 'up'), down: sum(p.asks, 'down'), ms: Math.max(...p.asks.map((x) => x.to)) - Math.min(...p.asks.map((x) => x.from)) });
          await p.context().close();
        }
      const same = JSON.stringify(text.old) === JSON.stringify(text.new);
      if (!same) bad++;
      const of = (l) => ({ requests: [...new Set(l.map((x) => x.requests))].join('/'), mostIds: l[0].mostIds, bytesUp: median(l.map((x) => x.up)), bytesDown: median(l.map((x) => x.down)), msMedian: Math.round(median(l.map((x) => x.ms))), msMin: Math.round(Math.min(...l.map((x) => x.ms))), msMax: Math.round(Math.max(...l.map((x) => x.ms))) });
      const row = { net: net_, page, rows: text.old.length, rowsWithNoModel: text.old.filter((x) => x[1] === '—').length, sameModelsInEveryRow: same, old: of(got.old), new: of(got.new) };
      out.pages.push(row);
      console.log(JSON.stringify(row));
    }
  await Promise.all(['old', 'new'].map(async (side) => {
    const p = await open(port[side], '/', true);
    await ready(p);
    p.asks.length = 0;
    for (let i = 0; i < 20; i++) {
      await send(port[side]);
      await wait(1000);
    }
    await wait(6000);
    await ready(p);
    const rows = (await cells(p)).filter((x) => x[1] === 'live-model').length;
    if (rows !== 20) bad++;
    const row = { side, newTraces: 20, rowsWithTheirModel: rows, requests: p.asks.length, mostIds: Math.max(...p.asks.map((x) => x.ids)) };
    out.live.push(row);
    // One new trace alone: one request.
    p.asks.length = 0;
    await send(port[side]);
    await wait(6500);
    row.requestsForOneNewTrace = p.asks.length;
    console.log(JSON.stringify(row));
    await p.context().close();
  }));
  if (outFile) writeFileSync(outFile, JSON.stringify(out, null, 1) + '\n');
} finally {
  await browser.close();
  for (const k of kids) k.kill();
  await wait(500);
  rmSync(work, { recursive: true, force: true });
}
console.log(bad ? `FAIL: ${bad} page(s) differ` : 'ok: every row has the same models');
process.exit(bad ? 1 : 0);
