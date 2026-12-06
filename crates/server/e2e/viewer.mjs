// End-to-end test of the web viewer (D-ui-1 to D-ui-6): the real magpie-server with the demo data of
// scripts/demo.sh (the made-up `dev` data set imported, then live agent runs sent with scripts/send-trace.sh), driven
// in Chromium, Firefox and WebKit (Playwright), in light and in dark. Every number it checks on the page is checked
// against the API. Then a second server with --auth keys: the page asks for a key, refuses a wrong one, takes the
// right one. And every compressed copy of the built files (D-ui-8) is fetched with br and with gzip and must decode to
// the file as it is.
//
//   cargo build --release -p magpie-server && node bench/gen.mjs dev && (cd crates/server/e2e && npm ci && npx playwright install chromium firefox webkit && node viewer.mjs)
//   node viewer.mjs --browsers chromium        only some engines (default: chromium,firefox,webkit)
//   node viewer.mjs --shots <dir>     also writes the screenshots (list and trace, light and dark, 2x, Chromium) to <dir>
// MAGPIE_SERVER=<binary>, MAGPIE_DATA=<folder with dev/spans.ndjson> override the defaults.

import { spawn, spawnSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { request } from 'node:http';
import { brotliDecompressSync, gunzipSync } from 'node:zlib';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { chromium, firefox, webkit } from 'playwright';

const here = dirname(fileURLToPath(import.meta.url));
const repo = join(here, '../../..');
const bin = process.env.MAGPIE_SERVER ?? join(repo, 'target/release/magpie-server');
const data = join(process.env.MAGPIE_DATA ?? join(repo, 'data'), 'dev/spans.ndjson');
const shotsAt = process.argv.indexOf('--shots');
const shots = shotsAt > 0 ? process.argv[shotsAt + 1] : null;
const browsersAt = process.argv.indexOf('--browsers');
const engines = (browsersAt > 0 ? process.argv[browsersAt + 1] : 'chromium,firefox,webkit').split(',');
const ENGINES = { chromium, firefox, webkit };
let engine = 'chromium';
const dir = mkdtempSync(join(tmpdir(), 'magpie-viewer-e2e-'));
const servers = [];
let browser;
let failed = false;

function fail(msg) {
  failed = true;
  throw new Error(`viewer e2e: FAIL: ${msg}`);
}
function check(cond, msg) {
  if (!cond) fail(msg);
}
const say = (m) => console.error(`viewer e2e: ${m}`);

/** Starts the server; resolves with its HTTP base URL when its start line is out. */
function start(args) {
  const server = spawn(bin, [...args, '--http-addr', '127.0.0.1:0', '--grpc-addr', '127.0.0.1:0'], { stdio: ['ignore', 'ignore', 'pipe'] });
  servers.push(server);
  let log = '';
  return new Promise((resolve, reject) => {
    server.stderr.on('data', (d) => {
      log += d;
      const m = log.match(/OTLP\/HTTP and query API on (http:\/\/[\d.]+:\d+)/);
      if (m) resolve(m[1]);
    });
    server.on('exit', (code) => reject(new Error(`server ended (${code}):\n${log}`)));
    setTimeout(() => reject(new Error(`no start line in 60 s:\n${log}`)), 60_000);
  });
}

async function api(base, path, body, key) {
  const headers = { 'content-type': 'application/json', ...(key && { authorization: `Bearer ${key}` }) };
  const r = await fetch(base + path, body === undefined ? { headers } : { method: 'POST', headers, body: JSON.stringify(body) });
  check(r.ok, `${path}: ${r.status} ${await r.clone().text()}`);
  return r.json();
}

function sendTrace(base, ...args) {
  const r = spawnSync(join(repo, 'scripts/send-trace.sh'), ['--url', base, ...args], { encoding: 'utf8' });
  check(r.status === 0, `send-trace.sh ${args.join(' ')}: ${r.stderr}`);
}

const SCRIPT = '<script>alert(1)</script>';
const IMG = '<img src=x onerror=alert(2)>';

/** One run whose texts are HTML and script: its name, its input (OpenInference `input.value`) and an attribute. */
async function hostileRun(base) {
  const now = BigInt(Date.now()) * 1_000_000n;
  const attr = (key, v) => ({ key, value: { stringValue: v } });
  const body = {
    resourceSpans: [
      {
        resource: { attributes: [attr('service.name', 'e2e-hostile')] },
        scopeSpans: [
          {
            spans: [
              {
                traceId: 'e2e0000000000000000000000000beef',
                spanId: 'e2e000000000beef',
                name: SCRIPT,
                kind: 1,
                startTimeUnixNano: String(now),
                endTimeUnixNano: String(now + 1_000_000_000n),
                attributes: [attr('input.value', `hostilecheck ${IMG} ${SCRIPT}`), attr('output.value', `<b>bold</b> hostilecheck`), attr(SCRIPT, IMG)],
              },
            ],
          },
        ],
      },
    ],
  };
  const r = await fetch(`${base}/v1/traces`, { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify(body) });
  check(r.ok, `hostile run: ${r.status} ${await r.text()}`);
}

/** One GET with an Accept-Encoding of our choice (fetch would choose it): the status, the headers, the body bytes. */
function rawGet(base, path, accept) {
  return new Promise((resolve, reject) => {
    const req = request(base + path, { headers: accept ? { 'accept-encoding': accept } : {} }, (res) => {
      const parts = [];
      res.on('data', (c) => parts.push(c));
      res.on('end', () => resolve({ status: res.statusCode, headers: res.headers, body: Buffer.concat(parts) }));
    });
    req.on('error', reject);
    req.end();
  });
}

/** Every file of the build that has a .br and a .gz copy: as it is, with br, with gzip; both decode to the file. */
async function codingChecks(base) {
  const root = join(repo, 'crates/server/viewer');
  const walk = (d) => readdirSync(d, { withFileTypes: true }).flatMap((e) => (e.isDirectory() ? walk(join(d, e.name)) : [join(d, e.name)]));
  const all = walk(root);
  const withCopies = all.filter((f) => all.includes(`${f}.br`) && all.includes(`${f}.gz`));
  check(withCopies.length >= 5, `only ${withCopies.length} files with compressed copies`);
  for (const f of withCopies) {
    const rel = f.slice(root.length + 1);
    const path = rel === 'index.html' ? '/' : `/${rel}`;
    const file = readFileSync(f);
    const plain = await rawGet(base, path, null);
    check(plain.status === 200 && !plain.headers['content-encoding'] && plain.body.equals(file), `${path}: as it is`);
    check(plain.headers.vary === 'accept-encoding', `${path}: vary ${plain.headers.vary}`);
    const br = await rawGet(base, path, 'br');
    check(br.headers['content-encoding'] === 'br' && brotliDecompressSync(br.body).equals(file) && br.body.length < file.length, `${path}: br`);
    const gz = await rawGet(base, path, 'gzip');
    check(gz.headers['content-encoding'] === 'gzip' && gunzipSync(gz.body).equals(file) && gz.body.length < file.length, `${path}: gzip`);
  }
}

async function waitFor(what, fn, ms = 20_000) {
  const end = Date.now() + ms;
  for (;;) {
    const v = await fn();
    if (v) return v;
    if (Date.now() > end) fail(`waited ${ms} ms for ${what}`);
    await new Promise((r) => setTimeout(r, 200));
  }
}

/** A page that fails the test on a console error, an uncaught error, a dialog (alert) or a CSP report. */
async function newPage(scheme) {
  const page = await browser.newPage({ viewport: { width: 1440, height: 900 }, colorScheme: scheme, deviceScaleFactor: shots && engine === 'chromium' ? 2 : 1 });
  const problems = [];
  page.on('console', (m) => m.type() === 'error' && problems.push(`console: ${m.text()}`));
  page.on('pageerror', (e) => problems.push(`page error: ${e.message}`));
  page.on('dialog', (d) => {
    problems.push(`a dialog opened: ${d.message()}`);
    d.dismiss();
  });
  await page.addInitScript(() => {
    window.__csp = [];
    document.addEventListener('securitypolicyviolation', (e) => window.__csp.push(`${e.violatedDirective} ${e.blockedURI}`));
  });
  page.done = async () => {
    const csp = await page.evaluate(() => window.__csp);
    check(csp.length === 0, `${engine} ${scheme}: CSP reports: ${csp.join('; ')}`);
    check(problems.length === 0, `${engine} ${scheme}: ${problems.join('; ')}`);
    await page.close();
  };
  return page;
}

/**
 * A click. Playwright 1.65's WebKit on macOS 26 delivers mouse events at wrong coordinates, on any page (a page
 * with one button fails too; 2026-12-04, WebKit 27.2, macOS 26.5.2): there the click is a DOM click event on the
 * element, so the viewer still runs in WebKit's engine, without a check of pointer hit-testing. Every other engine
 * and system (CI: Linux) gets a real mouse click.
 */
const click = (locator) => (engine === 'webkit' && process.platform === 'darwin' ? locator.dispatchEvent('click') : locator.click());

const text = async (page, testid) => (await page.getByTestId(testid).first().textContent())?.trim();

async function demoChecks(base, scheme) {
  const page = await newPage(scheme);
  // The browser gets the script compressed (D-ui-8): every engine takes gzip at least.
  const script = page.waitForResponse((r) => /\/ui\/a\/index-[^/]+\.js$/.test(r.url()));
  const res = await page.goto(base + '/');
  const coding = (await (await script).allHeaders())['content-encoding'];
  check(coding === 'br' || coding === 'gzip', `${engine}: the script came with content-encoding ${coding}`);
  if (scheme === 'light') say(`${engine}: the script came as ${coding}`);
  const csp = res.headers()['content-security-policy'];
  check(csp.includes("default-src 'self'") && csp.includes("require-trusted-types-for 'script'") && !csp.includes('unsafe'), `CSP: ${csp}`);

  // The list: the counts and the numbers of the summary are those of the API.
  const all = await api(base, '/v1/traces/find', { limit: 0 });
  const stats = await api(base, '/v1/traces/stats', { query: { filter: {} }, bars: 49 });
  await page.getByTestId('trace-row').first().waitFor();
  check((await text(page, 'list-subtitle')) === `${all.count.toLocaleString('en-US')} traces`, `subtitle ${await text(page, 'list-subtitle')} for ${all.count}`);
  check((await text(page, 'stat-failed')).startsWith(String(stats.failed)), `failed: ${await text(page, 'stat-failed')} vs ${stats.failed}`);
  check((await text(page, 'showing')) === `Showing 50 of ${all.count} · newest first`, `showing: ${await text(page, 'showing')}`);
  const bars = await page.locator('[data-testid=bars] svg > g').count();
  check(bars === stats.buckets.length, `${bars} bars for ${stats.buckets.length} buckets`);
  const bg = await page.evaluate(() => getComputedStyle(document.body).backgroundColor);
  check(bg === (scheme === 'dark' ? 'rgb(12, 12, 12)' : 'rgb(255, 255, 255)'), `${scheme}: background ${bg}`);
  check((await page.getByTestId('store-size').textContent()).includes(`${all.count} traces`), 'the store size names the traces');
  // Load more.
  await click(page.getByRole('button', { name: /^Load \d+ more$/ }));
  await waitFor('100 rows', async () => (await page.getByTestId('trace-row').count()) === 100);

  // A search as you type (D-ui-10): no Enter; after a pause the list follows, the last word as the start of a word.
  await page.getByTestId('search').pressSequentially('refun', { delay: 30 });
  const typed = await api(base, '/v1/traces/find', { anySpan: [{ text: { prefix: 'refun' } }], limit: 0 });
  check(typed.count > 0, 'the demo runs have a word that starts with refun');
  await waitFor('the search as you type', async () => (await text(page, 'list-subtitle'))?.startsWith(`${typed.count} match your search`));
  check((await page.getByTestId('search').inputValue()) === 'refun', 'the box keeps what was typed');
  // Enter searches at once; a quoted word is a whole word. The count of the API, and the word marked in yellow.
  await page.getByTestId('search').fill('"refund"');
  await page.getByTestId('search').press('Enter');
  const found = await api(base, '/v1/traces/find', { anySpan: [{ text: { phrase: 'refund' } }], limit: 0 });
  check(found.count > 0, 'the demo runs have the word refund');
  await waitFor('the search', async () => (await text(page, 'list-subtitle'))?.startsWith(`${found.count} match your search`));
  check((await text(page, 'search-time')).startsWith(`${found.count} trace`), `search time: ${await text(page, 'search-time')}`);
  const marks = await page.locator('[data-testid=trace-match] mark').allTextContents();
  check(marks.length > 0 && marks.every((m) => m.toLowerCase() === 'refund'), `marks: ${marks}`);
  if (shots && engine === 'chromium') {
    await page.waitForTimeout(800); // the bars fade in
    await page.screenshot({ path: join(shots, `list-${scheme}.png`) });
  }

  // A trace (the failed run "charged twice"): the tree has the spans of the API; the selected span, its find box, the tabs.
  await click(page.getByTestId('trace-row').filter({ hasText: 'charged twice' }));
  await page.getByTestId('span-detail').waitFor();
  const traceId = decodeURIComponent(page.url().match(/#\/trace\/([^?]+)/)[1]);
  const list = await api(base, `/v1/traces/${encodeURIComponent(traceId)}/spans?limit=2000`);
  await waitFor('the span rows', async () => (await page.getByTestId('span-row').count()) === list.count);
  check((await page.getByTestId('span-hits').count()) > 0, 'the spans that match have their hits');
  // The model call: its messages, with the word marked, and "1 of n" in the find box.
  const model = list.spans.find((s) => s.kind === 'model_generation');
  await click(page.locator(`[data-span="${model.spanId}"]`));
  await waitFor('the model call', async () => (await text(page, 'span-name')) === model.name);
  const count = await waitFor('the find count', async () => (await text(page, 'find-count'))?.match(/^1 of (\d+)$/)?.[1]);
  if (Number(count) > 1) {
    await click(page.getByTestId('find-next'));
    check((await text(page, 'find-count')) === `2 of ${count}`, `after next: ${await text(page, 'find-count')}`);
    await click(page.getByTestId('find-prev'));
  }
  if (shots && engine === 'chromium') {
    await page.waitForTimeout(500);
    await page.screenshot({ path: join(shots, `trace-${scheme}.png`) });
  }
  await click(page.getByTestId('tab-raw'));
  check((await page.getByTestId('panel-raw').textContent()).includes(`"traceId": "${traceId}"`), 'raw JSON');
  await click(page.getByTestId('tab-attributes'));
  check((await page.getByTestId('span-fields').textContent()).includes(model.spanId), 'span fields');
  // Keyboard: down moves the selection in the tree.
  await page.getByTestId('span-tree').focus();
  await page.keyboard.press('ArrowDown');
  await waitFor('a new selection', async () => (await text(page, 'span-name')) !== model.name);

  // HTML and script in values: shown as text, no element, no alert.
  await page.goto(base + '/#/?q=hostilecheck');
  await waitFor('the hostile run', async () => (await text(page, 'trace-name')) === SCRIPT);
  check((await page.getByTestId('trace-match').first().textContent()).includes(IMG), 'the preview shows the img tag as text');
  await click(page.getByTestId('trace-row').first());
  await waitFor('its title', async () => (await text(page, 'trace-title')) === SCRIPT);
  await page.getByTestId('span-detail').waitFor();
  check((await page.getByTestId('panel-messages').textContent()).includes(IMG), 'the input shows the img tag as text');
  await click(page.getByTestId('tab-attributes'));
  check((await page.getByTestId('panel-attributes').textContent()).includes(SCRIPT), 'an attribute key with a script tag');
  const injected = await page.evaluate(() => document.querySelectorAll('img, iframe, object, embed, script:not([src])').length);
  check(injected === 0, `${injected} elements made from values`);

  // Sessions: the demo session and its traces.
  await page.goto(base + '/#/sessions');
  await page.getByTestId('session-row').first().waitFor();
  await page.goto(base + '/#/session/demo-session-1');
  await waitFor('the session', async () => (await text(page, 'session-title')) === 'demo-session-1');
  check((await page.getByTestId('trace-row').count()) >= 3, 'the session has its 3 demo runs');

  // Live: a new run shows in the list within a few seconds, with no click.
  await page.goto(base + '/');
  await page.getByTestId('trace-row').first().waitFor();
  const before = (await api(base, '/v1/traces/find', { limit: 0 })).count;
  sendTrace(base, '--text', `A live run for the ${scheme} check`, '--user', 'user-live');
  await waitFor('the live run', async () => (await text(page, 'list-subtitle')) === `${(before + 1).toLocaleString('en-US')} traces`, 15_000);
  await page.done();
}

/** A second server with --auth keys and one run in it. */
async function keyedServer() {
  const r = spawnSync(bin, ['keygen', '--tenant', 'default', '--rights', 'read,write'], { encoding: 'utf8' });
  check(r.status === 0, `keygen: ${r.stderr}`);
  const key = r.stderr.trim().split('\n').at(-1);
  writeFileSync(join(dir, 'keys.jsonl'), r.stdout);
  const base = await start(['--dir', join(dir, 'keyed'), '--auth', 'keys', '--keys-file', join(dir, 'keys.jsonl'), '--durability', 'none']);
  sendTrace(base, '--key', key, '--text', 'A run of the server with keys');
  await waitFor('the keyed run', async () => (await api(base, '/v1/traces/find', { limit: 0 }, key)).count === 1);
  return { base, key };
}

async function keyChecks({ base, key }) {
  const page = await newPage('light');
  // The 401s of the first load are expected: the page asks for a key.
  page.removeAllListeners('console');
  await page.goto(base + '/');
  await page.getByTestId('key-input').waitFor();
  await page.getByTestId('key-input').fill('mgp_' + '0'.repeat(64));
  await page.getByTestId('key-input').press('Enter');
  await page.getByText('The server did not take this key.').waitFor();
  await page.getByTestId('key-input').fill(key);
  await page.getByTestId('key-input').press('Enter');
  await waitFor('the list with the key', async () => (await page.getByTestId('trace-row').count()) === 1);
  check(!page.url().includes(key.slice(4)), 'the key is never in the URL');
  check((await page.evaluate(() => sessionStorage.getItem('magpie.apiKey'))) === key, 'the key is in sessionStorage');
  await click(page.getByRole('button', { name: 'Forget key' }));
  check((await page.evaluate(() => sessionStorage.getItem('magpie.apiKey'))) === null, 'the key is forgotten');
  await page.done();
}

try {
  check(spawnSync(bin, ['--help']).status !== null, `no binary at ${bin}`);
  let lines;
  try {
    lines = readFileSync(data, 'utf8');
  } catch {
    fail(`no data set at ${data}: make it with node bench/gen.mjs dev`);
  }
  // As scripts/demo.sh: the data set's spanType is the store's kind.
  say('importing the dev data set');
  const imp = spawnSync(bin, ['import', '--dir', join(dir, 'store'), '--format', 'magpie', '--memory-mb', '512', '-'], { input: lines.replace(/"spanType":/g, '"kind":'), encoding: 'utf8', maxBuffer: 1 << 26 });
  check(imp.status === 0, `import: ${imp.stderr}`);
  const base = await start(['--dir', join(dir, 'store'), '--durability', 'none']);
  say(`server on ${base}; sending the demo runs`);
  // The live runs of scripts/demo.sh, and a few more.
  sendTrace(base, '--session', 'demo-session-1', '--user', 'user-demo');
  sendTrace(base, '--session', 'demo-session-1', '--user', 'user-demo', '--text', 'The refund for order 1042 has not arrived after 10 days. Where is it?');
  sendTrace(base, '--session', 'demo-session-1', '--user', 'user-demo', '--fail', '--text', 'Please cancel order 1042 and close my account.');
  sendTrace(base, '--user', 'user-17', '--text', 'What is your refund policy for the annual plan if I cancel before the month ends?');
  sendTrace(base, '--user', 'user-23', '--fail', '--text', 'I was charged twice for order 77. Please refund one of the charges.');
  await hostileRun(base);
  await waitFor('the runs in the store', async () => (await api(base, '/v1/traces/find', { limit: 0 })).count === 156);
  if (shots) mkdirSync(shots, { recursive: true });
  say('the compressed copies');
  await codingChecks(base);
  const keyed = await keyedServer();
  for (const name of engines) {
    check(name in ENGINES, `--browsers: no engine ${name}`);
    engine = name;
    browser = await ENGINES[name].launch();
    for (const scheme of ['light', 'dark']) {
      say(`${engine}: checks in ${scheme}`);
      await demoChecks(base, scheme);
    }
    say(`${engine}: checks with --auth keys`);
    await keyChecks(keyed);
    await browser.close();
    browser = null;
  }
  say(`PASS (${engines.join(', ')})`);
} catch (e) {
  failed = true;
  console.error(e.message ?? e);
} finally {
  await browser?.close();
  for (const s of servers) s.kill('SIGINT');
  await Promise.all(servers.map((s) => new Promise((r) => (s.exitCode !== null ? r() : s.on('exit', r)))));
  rmSync(dir, { recursive: true, force: true });
  process.exitCode = failed ? 1 : 0;
}
