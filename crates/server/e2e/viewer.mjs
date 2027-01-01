// End-to-end test of the web viewer (D-ui-1 to D-ui-6): the real magpie-server with the demo data of
// scripts/demo.sh (the made-up `dev` data set imported, then live agent runs sent with scripts/send-trace.sh), driven
// in Chromium, Firefox and WebKit (Playwright), in light and in dark. Every number it checks on the page is checked
// against the API. Then a second server with --auth keys: the page asks for a key, refuses a wrong one, takes the
// right one. And every compressed copy of the built files (D-ui-8) is fetched with br and with gzip and must decode to
// the file as it is. "Why did it break?" (ANU-135) runs twice: its layout and its keys on a made-up answer
// (`whyLayout`), and its numbers against `POST /v1/traces/why` of the server (`whyReal`). A trace of 1,500 spans
// (`longTree`): the page holds few rows, the visible ones are those of the API, also while the trace grows.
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
      const m = log.match(/(http:\/\/[\d.]+:\d+) \(OTLP\/HTTP\)/);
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

  await sideChecks(base, page);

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

/**
 * The list beside the search box (ANU-162), on the run of `hostileRun`: `hostilecheck` is in its input and in its
 * output, `onerror` only in its input, `bold` only in its output. The counts are those of the API, the marks are on
 * the asked side only, Back and Forward change the side, and it fits at 375 px.
 */
async function sideChecks(base, page) {
  const side = page.getByRole('combobox', { name: 'Search in' });
  const counts = async (word) => {
    const of = async (key) => (await api(base, '/v1/traces/find', { anySpan: [{ and: [{ [key]: { words: 'hostilecheck' } }, { [key]: { prefix: word } }] }], limit: 0 })).count;
    return { both: await of('text'), input: await of('inputText'), output: await of('outputText') };
  };
  const shows = (n) => waitFor(`${n} traces`, async () => (await text(page, 'list-subtitle'))?.startsWith(`${n} match your search`));
  for (const [word, want] of [['onerror', { both: 1, input: 1, output: 0 }], ['bold', { both: 1, input: 0, output: 1 }]]) {
    const n = await counts(word);
    check(JSON.stringify(n) === JSON.stringify(want), `${word}: the API gives ${JSON.stringify(n)}`);
    await page.goto(`${base}/#/?q=hostilecheck%20${word}`);
    await shows(n.both);
    check((await side.inputValue()) === 'both', 'a URL with no side is a search of both');
    for (const s of ['input', 'output']) {
      await side.selectOption(s);
      await shows(n[s]);
      check(new URL(page.url()).hash.includes(`in=${s}`), `the URL holds the side: ${page.url()}`);
    }
    await page.goBack();
    await shows(n.input);
    check((await side.inputValue()) === 'input', 'Back goes to the side before');
    await page.goForward();
    await shows(n.output);
    check((await side.inputValue()) === 'output', 'Forward goes to the side after');
  }
  // The word is on both sides: each side marks its own text only, in the list and in the trace.
  for (const [s, own, other] of [['input', 'onerror', 'bold'], ['output', 'bold', 'onerror']]) {
    await page.goto(`${base}/#/?q=hostilecheck&in=${s}`);
    await waitFor(`the row of the ${s}`, async () => (await page.getByTestId('trace-match').count()) === 1 && (await text(page, 'trace-match')).includes(own));
    await click(page.getByTestId('trace-row').first());
    await page.getByTestId('span-detail').waitFor();
    check(page.url().includes(`in=${s}`), `the trace keeps the side: ${page.url()}`);
    await waitFor('the find count', async () => (await text(page, 'find-count')) === '1 of 1');
    const blocks = await page.getByTestId('block-text').evaluateAll((all) => all.map((e) => ({ text: e.textContent, marks: e.querySelectorAll('mark').length })));
    check(blocks.some((b) => b.text.includes(own) && b.marks === 1) && blocks.some((b) => b.text.includes(other) && b.marks === 0), `${s}: the marks: ${JSON.stringify(blocks)}`);
    await waitFor('the hits of the span', async () => (await text(page, 'span-hits')) === '1');
  }
  // A phone: the list is under the box, whole, and it works.
  const size = page.viewportSize();
  await page.setViewportSize({ width: 375, height: 800 });
  await page.goto(`${base}/#/?q=hostilecheck`);
  await shows(1);
  const [b, box] = [await side.boundingBox(), await page.getByTestId('search').boundingBox()];
  check(b.x >= 0 && b.x + b.width <= 375 && b.height >= 44 && b.y >= box.y + box.height, `the side at 375 px: ${JSON.stringify(b)}`);
  await side.selectOption('output');
  await waitFor('the row of the output', async () => (await text(page, 'trace-match'))?.includes('bold'));
  await page.setViewportSize(size);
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

// ---- "Why did it break?" (ANU-135) ----

const pageText = (page) => page.locator('main').first().textContent();
/** How far the page scrolls sideways (px): 0 is right. */
const sideways = (page) => page.evaluate(() => Math.max(0, document.documentElement.scrollWidth - window.innerWidth));

/**
 * The page on a made-up answer (web/viewer/src/test/why-answer.json, its example runs replaced by a run of the store):
 * the layout of the design at 1440 px, no sideways scroll at any width, also with very long and right-to-left words and
 * 20 facts, and the whole way with the keyboard: the list, the button, an example run, Back.
 */
async function whyLayout(base, scheme) {
  const page = await newPage(scheme);
  const answer = JSON.parse(readFileSync(join(repo, 'web/viewer/src/test/why-answer.json'), 'utf8'));
  const failed = (await api(base, '/v1/traces/find', { filter: { hasError: true, userId: 'user-23' }, limit: 1 })).traces[0];
  const spans = (await api(base, `/v1/traces/${failed.traceId}/spans?limit=100`)).spans;
  const step = spans.find((s) => s.hasError && s.parentSpanId) ?? spans.find((s) => s.hasError);
  for (const f of [...answer.facts, ...answer.errors]) f.examples = f.examples.map(() => ({ traceId: failed.traceId, spanId: step.spanId }));
  let given = answer;
  const asked = [];
  await page.route('**/v1/traces/why', (r) => {
    asked.push(r.request().postDataJSON());
    return r.fulfill({ json: given });
  });

  // From the list, with the keyboard.
  await page.goto(base + '/#/?errors=true&range=30d');
  await page.getByTestId('why').focus();
  await page.keyboard.press('Enter');
  await page.getByTestId('why-fact').first().waitFor();
  check(/#\/why\?range=30d$/.test(page.url()), `the URL holds the question: ${page.url()}`);
  check(asked.length === 1 && asked[0].a.filter.hasError === true && asked[0].b.filter.hasError === false && asked[0].a.filter.from === asked[0].b.filter.from, `the question: ${JSON.stringify(asked)}`);
  check((await text(page, 'why-title')) === '638 failed runs against 17,764 good ones, last 30 days', await text(page, 'why-title'));
  if (shots && engine === 'chromium') await page.screenshot({ path: join(shots, `why-${scheme}.png`) });

  // The design at 1440 px: columns at 32 and 592, rows of 92 and 56, a full bar of 580.
  const box = (l) => l.boundingBox();
  const near = (a, b, what) => check(Math.abs(a - b) <= 1.5, `${engine} ${scheme}: ${what}: ${a}, not ${b}`);
  const fact = page.getByTestId('why-fact').first();
  const bar = (row, which) => row.getByTestId(which).locator('[aria-hidden]');
  near((await box(fact)).height, 92, 'the height of a fact');
  near((await box(page.getByTestId('why-error').first())).height, 56, 'the height of an error');
  near((await box(bar(fact, 'bar-failed'))).x, 592, 'the left of a bar');
  near((await box(bar(fact, 'bar-failed'))).width, (580 * 412) / 638, 'the red bar');
  near((await box(bar(fact, 'bar-good'))).width, 3, 'the smallest bar');
  const [link] = [await box(fact.getByTestId('why-show'))];
  near(link.x + link.width, 1408, 'the right of "Show 2"');

  // "Show 2" with the keyboard, then the first run: its page, at the step of the fact. Back: still open, not asked again.
  await fact.getByTestId('why-show').focus();
  await page.keyboard.press('Enter');
  await waitFor('two example runs', async () => (await page.getByTestId('why-example').count()) === 2);
  if (engine !== 'webkit') {
    // WebKit's Tab goes to links only with a setting of the system.
    await page.keyboard.press('Tab');
    check((await page.evaluate(() => document.activeElement?.dataset.testid)) === 'why-open', 'Tab goes from "Show 2" to the first run');
  }
  await page.getByTestId('why-open').first().focus();
  await page.keyboard.press('Enter');
  await page.getByTestId('span-detail').waitFor();
  check(page.url().includes(`/trace/${failed.traceId}?span=${step.spanId}`), `the run at the step: ${page.url()}`);
  await waitFor('the step', async () => (await text(page, 'span-name')) === step.name);
  await page.goBack();
  await waitFor('the open runs after Back', async () => (await page.getByTestId('why-example').count()) === 2);
  check(asked.length === 1, `${asked.length} questions for one`);

  // Every width, with the worst texts and 20 facts.
  const long = 'mcp__orders__'.padEnd(400, 'x');
  const part = [
    { kind: 'phrase', field: 'toolResult', tool: long, text: 'a', longer: `${long} ${IMG}`, words: 40 },
    { kind: 'order', field: 'step', text: long, then: long },
    { kind: 'phrase', field: 'toolResult', tool: 'بحث_الطلبات', text: 'تم تجاوز حد المعدل' },
    { kind: 'value', field: `attributes.${long}`, text: SCRIPT },
  ];
  const big = { with: 9_876_543, of: 9_876_543 };
  given = { ...answer, facts: Array.from({ length: 20 }, (_, i) => ({ ...answer.facts[0], parts: [part[i % 4]], a: big, b: big, inside: i === 3 ? 0 : undefined })), errors: [{ ...answer.errors[0], parts: [{ kind: 'phrase', field: 'error', text: long }], a: big }], notLookedAt: [long], notes: [long] };
  for (const width of [375, 768, 1024, 1440, 1920]) {
    await page.setViewportSize({ width, height: 900 });
    await page.goto(`${base}/#/why?range=7d&open=f0&q=${width}${long}`);
    await waitFor(`the facts at ${width}`, async () => (await page.getByTestId('why-filters').textContent()).includes(String(width)) && (await page.getByTestId('why-fact').count()) === 5);
    await click(page.getByRole('button', { name: 'Show 15 more' }));
    await waitFor('20 facts', async () => (await page.getByTestId('why-fact').count()) === 20);
    await click(page.getByTestId('why-more').locator('summary'));
    check((await sideways(page)) === 0, `${engine} ${scheme}: the page scrolls sideways by ${await sideways(page)} px at ${width}`);
    // No count runs into "Show 2" next to it.
    const cut = await page.evaluate(() =>
      [...document.querySelectorAll('[data-testid=why-fact], [data-testid=why-error]')].filter((row) => {
        const show = row.querySelector('[data-testid=why-show]').getBoundingClientRect();
        return [...row.querySelectorAll('[data-testid^=bar-] span span:last-child')].some((n) => {
          const r = n.getBoundingClientRect();
          return r.right > document.documentElement.clientWidth || (r.right > show.left && r.bottom > show.top && r.top < show.bottom);
        });
      }).length);
    check(cut === 0, `${engine} ${scheme}: ${cut} rows have a count over another text at ${width}`);
  }
  const injected = await page.evaluate(() => document.querySelectorAll('img, iframe, object, embed, script:not([src])').length);
  check(injected === 0, `${injected} elements made from values of the answer`);
  await page.done();
}

const LONG = 'e2e00000000000000000000000001500';
/** Spans `from` to `to` of the long run: span 0 is the root, `under` the parent of the others. */
async function longRun(base, from, to, under = 0) {
  const id = (i) => String(i + 1).padStart(16, '0');
  const t0 = BigInt(1_796_000_000_000) * 1_000_000n;
  const spans = [];
  for (let i = from; i < to; i++) spans.push({ traceId: LONG, spanId: id(i), ...(i && { parentSpanId: id(under) }), name: `step ${i}`, kind: 1, startTimeUnixNano: String(t0 + BigInt(i) * 1_000_000n), endTimeUnixNano: String(t0 + BigInt(i + 5) * 1_000_000n) });
  const r = await fetch(`${base}/v1/traces`, { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ resourceSpans: [{ scopeSpans: [{ spans }] }] }) });
  check(r.ok, `the long run: ${r.status} ${await r.text()}`);
  await waitFor(`${to} spans`, async () => (await api(base, `/v1/traces/${LONG}/spans?limit=1`)).count === to);
}

/** A long tree draws the rows near the visible part only: what is visible is the same as with every row. */
async function longTree() {
  const base = await start(['--dir', join(dir, `long-${engine}`), '--durability', 'none']);
  await longRun(base, 0, 1500);
  const page = await newPage('light');
  await page.goto(`${base}/#/trace/${LONG}`);
  await page.getByTestId('span-detail').waitFor();
  const area = page.getByRole('region', { name: 'Span tree' });
  const scroll = (y) => area.evaluate((a, y) => (a.scrollTop = y), y);
  /** Waits until every visible place has its row, and gives the first visible row and its place. */
  const look = (what, want) =>
    waitFor(what, async () => {
      const v = await area.evaluate((a) => {
        const box = a.getBoundingClientRect();
        const all = [...a.querySelectorAll('[data-testid=span-row]')];
        const rows = all.map((e) => ({ name: e.querySelector('.truncate').textContent, y: Math.round(e.getBoundingClientRect().top - box.top), selected: e.ariaSelected === 'true' })).filter((r) => r.y > -36 && r.y < box.height);
        return { drawn: all.length, height: a.scrollHeight, rows, full: rows.every((r, i) => i === 0 || r.y === rows[i - 1].y + 36) && rows.length >= Math.floor((box.height - 100) / 36) };
      });
      return v.drawn < 200 && v.full && want(v) && v;
    });
  await look('the first rows', (v) => v.rows[0].name === 'step 0' && v.rows[0].selected && v.height > 1500 * 36);
  await scroll(20_007);
  // 44 px of header: row (20,007 - 44) / 36 = 554.
  await look('the rows in the middle', (v) => v.rows[0].name === 'step 554' && v.rows[0].y === -19);
  await click(page.locator('[data-testid=span-row]', { hasText: /^step 560/ }));
  await look('the clicked row', (v) => v.rows[0].name === 'step 554' && v.rows.some((r) => r.name === 'step 560' && r.selected));
  // The trace grows above the visible rows (children of step 3), and the page reads it again: nothing moves.
  await longRun(base, 1500, 1600, 3);
  await page.waitForTimeout(5200); // the answers are fresh for 5 s
  await page.evaluate(() => (window.dispatchEvent(new Event('offline')), window.dispatchEvent(new Event('online'))));
  await look('the longer tree, with the same rows in view', (v) => v.height > 1600 * 36 && v.rows[0].name === 'step 554' && v.rows[0].y === -19 && v.rows.some((r) => r.name === 'step 560' && r.selected));
  // An arrow key with the selected row far away: the row after it is selected, and the list keeps the focus. (Not
  // checked: that the view goes there. The router puts the old scroll position back after most key presses, F191.)
  await scroll(0);
  await look('the first rows again', (v) => v.rows[0].name === 'step 0');
  await page.getByTestId('span-tree').evaluate((e) => e.focus({ preventScroll: true }));
  await page.keyboard.press('ArrowDown');
  await waitFor('the span after the selected one', async () => (await text(page, 'span-name')) === 'step 561');
  check(await page.getByTestId('span-tree').evaluate((e) => e === document.activeElement), 'the list keeps the focus');
  await scroll(20_007 + 100 * 36); // 100 rows came in above
  await look('its row', (v) => v.rows[0].name === 'step 554' && v.rows.some((r) => r.name === 'step 561' && r.selected));
  await scroll(1e9);
  await look('the last rows', (v) => v.rows.at(-1).name === 'step 1499');
  await page.done();
}

/** 240 made-up runs of a support agent, as scripts/why-example.py: 60 fail at `issue_refund`, 45 of them paid with a gift card. */
async function supportRuns(base) {
  const now = Date.now() - 3_600_000;
  const attr = (key, v) => ({ key, value: { stringValue: v } });
  const spans = [];
  for (let i = 0; i < 240; i++) {
    const failed = i % 4 === 0;
    const paid = failed && i % 16 !== 0 ? 'gift card' : ['visa', 'mastercard', 'paypal'][i % 3];
    const traceId = `135e2e${String(i).padStart(26, '0')}`;
    const span = (n, name, at, attributes, error) =>
      spans.push({ traceId, spanId: `${n}${String(i).padStart(15, '0')}`, ...(n > 1 && { parentSpanId: `1${String(i).padStart(15, '0')}` }), name, kind: 1, startTimeUnixNano: `${now + i * 1000 + at}000000`, endTimeUnixNano: `${now + i * 1000 + at + 50}000000`, attributes, status: error ? { code: 2, message: error } : { code: 1 } });
    const tool = (n, name, at, result, error) => span(n, `execute_tool ${name}`, at, [attr('gen_ai.operation.name', 'execute_tool'), attr('gen_ai.tool.name', name), ...(result ? [attr('gen_ai.tool.call.result', result)] : [])], error);
    span(1, 'invoke_agent support', 0, [attr('gen_ai.operation.name', 'invoke_agent')]);
    tool(2, 'lookup_order', 100, JSON.stringify({ status: 'delivered', paid_with: paid }));
    tool(3, 'issue_refund', 200, failed ? null : '{"refund":"ok"}', failed ? 'refund refused: no card on this payment' : undefined);
  }
  const r = await fetch(`${base}/v1/traces`, { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ resourceSpans: [{ resource: { attributes: [attr('service.name', 'support')] }, scopeSpans: [{ spans }] }] }) });
  check(r.ok, `the support runs: ${r.status} ${await r.text()}`);
  await waitFor('the support runs', async () => (await api(base, '/v1/traces/find', { limit: 0 })).count === 240);
}

/** A server with the support runs, or null when this server has no `POST /v1/traces/why` (it answers 405: it reads `why` as a trace id). */
async function whyServer() {
  const base = await start(['--dir', join(dir, 'why'), '--durability', 'none']);
  const r = await fetch(`${base}/v1/traces/why`, { method: 'POST', headers: { 'content-type': 'application/json' }, body: '{"a":{}}' });
  if (r.status === 404 || r.status === 405) return null;
  check(r.status === 400, `a question with no condition: ${r.status}`);
  await supportRuns(base);
  return base;
}

/** The page against the real route: its counts are those of the API, the known cause is the first fact, the example run has it. */
async function whyReal(base) {
  const page = await newPage('light');
  await page.goto(base + '/#/?range=24h');
  await click(page.getByTestId('why'));
  await page.getByTestId('why-fact').first().waitFor();
  const from = Date.now() - 86_400_000;
  const a = await api(base, '/v1/traces/why', { a: { filter: { hasError: true, from } }, b: { filter: { hasError: false, from } }, compare: 'beforeFailure', limit: 20 });
  check(a.a.runs === 60 && a.b.runs === 180 && a.facts[0].a.with === 45 && a.facts[0].b.with === 0, `the answer of the API: ${JSON.stringify(a.facts[0])}`);
  check((await text(page, 'why-title')) === '60 failed runs against 180 good ones, last 24 hours', await text(page, 'why-title'));
  const fact = page.getByTestId('why-fact').first();
  const words = await fact.getByTestId('why-words').textContent();
  check(words === 'lookup_order saidpaid_with: gift card', `the first fact: ${words}`);
  check((await fact.getByTestId('bar-failed').textContent()).endsWith('75%45 of 60') && (await fact.getByTestId('bar-good').textContent()).endsWith('0%0 of 180'), 'the counts of the first fact');
  check((await page.getByTestId('why-fact').count()) === Math.min(5, a.facts.length) && (await page.getByTestId('why-error').count()) === a.errors.length, 'every fact and error of the API');
  check((await text(page, 'why-error')).startsWith('refund refused: no card on this paymentissue_refund failed first'), `how they fail: ${await text(page, 'why-error')}`);
  check((await page.getByTestId('why-error').first().boundingBox()).height === 56, 'the height of a way to fail with two lines');
  check((await pageText(page)).includes('Nothing else separates these runs.') === (a.nothingElse && a.facts.length <= 5), '"nothing else" as the API says');
  if (shots && engine === 'chromium') await page.screenshot({ path: join(shots, 'why-real.png') });
  // The example run: the step of the fact, its words marked.
  await click(fact.getByTestId('why-show'));
  await click(page.getByTestId('why-compare').first());
  await waitFor('the compared run', async () => /^First difference: /.test(await text(page, 'why-compared')));
  await click(page.getByTestId('why-open').first());
  await waitFor('the marked words', async () => (await page.locator('[data-testid=span-detail] mark').allTextContents()).some((m) => /^gift/i.test(m)));
  check((await text(page, 'span-name')) === 'execute_tool lookup_order', `the step: ${await text(page, 'span-name')}`);
  // Runs that did not fail have no such button, and a link to them says it in one line.
  await page.goto(base + '/#/why?range=24h&service=nothing');
  await waitFor('no failed runs', async () => (await text(page, 'why-empty')) === 'No failed runs here.');
  await page.done();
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
  const why = await whyServer();
  if (!why) say('SKIPPED: "Why did it break?" against the real route: this server has no POST /v1/traces/why');
  for (const name of engines) {
    check(name in ENGINES, `--browsers: no engine ${name}`);
    engine = name;
    browser = await ENGINES[name].launch();
    for (const scheme of ['light', 'dark']) {
      say(`${engine}: checks in ${scheme}`);
      await demoChecks(base, scheme);
      await whyLayout(base, scheme);
    }
    if (why) await whyReal(why);
    say(`${engine}: a trace of 1,500 spans`);
    await longTree();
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
