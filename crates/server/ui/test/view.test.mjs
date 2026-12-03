// The viewer's helpers in Node, with no npm package: `node --test crates/server/ui/test/`.
// A small fake DOM records what the helpers make. The main check: values that hold HTML become text nodes, never
// elements, and no file of the viewer hands text to an HTML parser.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import * as v from '../view.mjs';

class Text {
  constructor(data) {
    this.data = data;
  }
  get textContent() {
    return this.data;
  }
}

class Element {
  constructor(tag) {
    this.tagName = tag.toUpperCase();
    this.childNodes = [];
    this.attributes = new Map();
    this.listeners = {};
    this.style = {};
  }
  setAttribute(k, value) {
    this.attributes.set(k, String(value));
  }
  appendChild(n) {
    if (!(n instanceof Element || n instanceof Text)) throw new TypeError('not a node');
    this.childNodes.push(n);
    return n;
  }
  addEventListener(event, fn) {
    (this.listeners[event] ??= []).push(fn);
  }
  get textContent() {
    return this.childNodes.map(c => c.textContent).join('');
  }
  set textContent(value) {
    this.childNodes = [new Text(String(value))];
  }
  set innerHTML(_) {
    throw new Error('innerHTML must not be used');
  }
  remove() {}
}

const doc = { createElement: t => new Element(t), createTextNode: d => new Text(d) };

function* all(n) {
  yield n;
  if (n instanceof Element) for (const c of n.childNodes) yield* all(c);
}
const elements = n => [...all(n)].filter(x => x instanceof Element);
const texts = n => [...all(n)].filter(x => x instanceof Text).map(t => t.data);

/** The page as a browser would write it out: text and attribute values escaped. */
const esc = s => s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;');
function html(n) {
  if (n instanceof Text) return esc(n.data);
  const attrs = [...n.attributes].map(([k, x]) => ` ${k}="${esc(x)}"`).join('');
  return `<${n.tagName.toLowerCase()}${attrs}>${n.childNodes.map(html).join('')}</${n.tagName.toLowerCase()}>`;
}

const SCRIPT = '<script>alert(1)</script>';
const IMG = '<img src=x onerror=alert(2)>';
const ALLOWED = new Set(['A', 'SPAN', 'DIV', 'PRE', 'P', 'SECTION', 'HEADER', 'H2', 'H3', 'DL', 'DT', 'DD', 'BUTTON', 'STRONG',
  'TABLE', 'THEAD', 'TBODY', 'TR', 'TH', 'TD']);

function assertOnlyText(node, ...values) {
  for (const e of elements(node)) {
    assert.ok(ALLOWED.has(e.tagName), `an element from data: ${e.tagName}`);
    for (const k of e.attributes.keys()) assert.ok(!k.startsWith('on') && k !== 'src' && k !== 'style', `attribute ${k}`);
    const href = e.attributes.get('href');
    if (href !== undefined) assert.ok(href.startsWith('#'), `link ${href}`);
  }
  const out = html(node);
  assert.ok(!/<script|<img|<svg|<b>/i.test(out), 'HTML from data reached the page');
  const all = texts(node).join('\n');
  for (const x of values) assert.ok(all.includes(x), `the text ${x} is shown as text`);
}

test('a span whose fields hold HTML is shown as text', () => {
  const span = {
    traceId: 't1', spanId: 's1', parentSpanId: '<b>p</b>', name: '<b>bold</b>', kind: '<svg onload=alert(3)>', model: IMG,
    startedAt: 1764000000000, endedAt: 1764000001500, inputTokens: 10, outputTokens: 5, cost: 0.0123, status: 'error',
    error: '<svg onload=alert(4)>', input: SCRIPT, output: IMG, userId: SCRIPT, sessionId: '"><script>alert(5)</script>',
    service: IMG, environment: SCRIPT, tags: [SCRIPT, IMG],
    attributes: { [SCRIPT]: IMG, nested: { x: '<iframe src=javascript:alert(6)>' } },
    events: [{ name: SCRIPT, time: 1764000000100, attributes: { 'exception.message': IMG } }],
  };
  const scores = [{ traceId: 't1', spanId: 's1', name: SCRIPT, value: 1, label: IMG, source: SCRIPT, comment: IMG, at: 1 }];
  const node = v.spanDetail(doc, span, scores, () => {});
  assertOnlyText(node, SCRIPT, IMG, '<b>bold</b>', '<svg onload=alert(4)>');
  const pres = elements(node).filter(e => e.tagName === 'PRE');
  assert.equal(pres.find(p => p.textContent === SCRIPT)?.textContent, SCRIPT, 'the input is one text node, as it came');
  assert.ok(pres.some(p => p.textContent === IMG), 'the output too');
  const session = elements(node).find(e => e.attributes.get('href')?.startsWith('#/session/'));
  assert.equal(session.attributes.get('href'), '#/session/%22%3E%3Cscript%3Ealert(5)%3C%2Fscript%3E');
  assert.ok(html(node).includes('&lt;script&gt;alert(1)&lt;/script&gt;'));
});

test('trace rows, session rows and the span tree show HTML as text', () => {
  const t = { traceId: '"><img src=x onerror=alert(1)>', rootSpanId: 's', startedAt: 1, endedAt: 9, name: SCRIPT, userId: IMG, sessionId: IMG,
    spanCount: 3, errorCount: 1, inputTokens: 1, outputTokens: 2, costNanos: 5, inputPreview: SCRIPT, outputPreview: IMG };
  const row = v.traceRow(doc, t);
  assertOnlyText(row, SCRIPT, IMG);
  assert.equal(row.attributes.get('href'), `#/trace/${encodeURIComponent(t.traceId)}`);
  assert.equal(row.attributes.get('data-trace'), t.traceId); // an attribute value: never parsed as HTML

  const s = { sessionId: SCRIPT, userId: IMG, startedAt: 1, endedAt: null, traceCount: 1, spanCount: 1, errorCount: 0, inputTokens: 0,
    outputTokens: 0, costNanos: 0, firstTraceId: 'a', lastTraceId: 'a', firstInput: IMG, lastOutput: SCRIPT };
  assertOnlyText(v.sessionRow(doc, s), SCRIPT, IMG);

  const spans = [
    { spanId: 'r', parentSpanId: null, name: SCRIPT, kind: IMG, model: SCRIPT, startedAt: 0, endedAt: 10, hasError: true },
    { spanId: 'c', parentSpanId: 'r', name: IMG, kind: 'tool_call', model: null, startedAt: 2, endedAt: 4, hasError: false },
  ];
  const rows = v.treeRows(doc, 't', v.spanTree(spans), 0, 10, 'c');
  rows.forEach(r => assertOnlyText(r));
  assert.ok(texts(rows[0]).includes(SCRIPT) && texts(rows[1]).includes(IMG));
  assert.equal(rows[1].attributes.get('class'), 'span-row selected');
  assert.ok(rows[0].attributes.get('class').includes('failed'));
  assert.equal(elements(rows[0]).find(e => e.attributes.get('class')?.startsWith('kind')).attributes.get('class'), 'kind k-other');
});

test('el refuses what could run code', () => {
  assert.throws(() => v.el(doc, 'a', { href: 'javascript:alert(1)' }), /# route/);
  assert.throws(() => v.el(doc, 'a', { href: 'https://example.com' }), /# route/);
  assert.throws(() => v.el(doc, 'div', { onclick: 'alert(1)' }), /not allowed/);
  assert.throws(() => v.el(doc, 'img', { src: 'x' }), /not allowed/);
  assert.throws(() => v.el(doc, 'div', { srcdoc: SCRIPT }), /not allowed/);
  assert.throws(() => v.el(doc, 'div', null, { not: 'a node' }), /not a node/); // a plain object is never shown
  const d = v.el(doc, 'div', { class: SCRIPT, title: IMG, 'data-x': SCRIPT }, SCRIPT, 3, null, false, [IMG]);
  assert.deepEqual(texts(d), [SCRIPT, '3', IMG]);
});

test('no file of the viewer parses text as HTML or runs text as code', () => {
  const read = f => readFileSync(new URL(`../${f}`, import.meta.url), 'utf8');
  for (const f of ['app.mjs', 'view.mjs']) {
    const src = read(f).replace(/\/\/.*$/gm, ''); // comments may name what is not used
    for (const bad of [/innerHTML/, /outerHTML/, /insertAdjacentHTML/, /document\.write/, /\beval\s*\(/, /new\s+Function/, /setTimeout\(\s*['"`]/,
      /DOMParser/, /createContextualFragment/, /srcdoc/]) {
      assert.ok(!bad.test(src), `${f} uses ${bad}`);
    }
  }
  const page = read('index.html');
  assert.ok(!/<script(?![^>]*\ssrc=)/i.test(page), 'index.html has an inline script');
  assert.ok(!/\son[a-z]+=/i.test(page), 'index.html has an inline event handler');
  assert.ok(!/\sstyle=/i.test(page), 'index.html has a style attribute (the CSP blocks it)');
  assert.ok(!/(src|href)="(https?:)?\/\//i.test(page), 'index.html loads a file from another origin');
  assert.ok(!/@import|url\(\s*['"]?(https?:)?\/\//i.test(read('app.css')), 'app.css loads a file from another origin');
});

test('the search box becomes the right text conditions', () => {
  assert.deepEqual(v.texts('refund policy'), [{ words: 'refund policy' }]);
  assert.deepEqual(v.texts('"refund policy"'), [{ phrase: 'refund policy' }]);
  assert.deepEqual(v.texts('late "order status" refund'), [{ words: 'late refund' }, { phrase: 'order status' }]);
  assert.deepEqual(v.texts('"refund policy"', 'phrase'), [{ phrase: 'refund policy' }]);
  assert.deepEqual(v.texts('fund pol', 'contains'), [{ contains: 'fund pol' }]);
  assert.deepEqual(v.texts('  '), []);
  assert.deepEqual(v.texts('""'), []);
  const now = 1_764_000_000_000;
  assert.deepEqual(v.traceQuery({ q: 'refund "order status"', model: ' gpt-x ', errors: '1', user: 'u1', session: 's1', range: '1h' }, now), {
    filter: { from: now - 3600e3, hasError: true, userId: 'u1', sessionId: 's1' },
    anySpan: [{ and: [{ text: { words: 'refund' } }, { text: { phrase: 'order status' } }] }, { model: 'gpt-x' }],
    limit: 50,
    previewChars: 200,
  });
  assert.deepEqual(v.traceQuery({}, now), { filter: {}, limit: 50, previewChars: 200 });
  const custom = v.traceQuery({ range: 'custom', from: '2026-01-02T03:04', to: '' }, now);
  assert.deepEqual(custom.filter, { from: new Date('2026-01-02T03:04').getTime(), to: undefined });
  assert.deepEqual(JSON.parse(JSON.stringify(custom.filter)), { from: new Date('2026-01-02T03:04').getTime() }); // no "to" sent
  assert.deepEqual(v.sessionQuery({ user: 'u', range: '24h' }, now), { filter: { from: now - 86400e3, userId: 'u' }, limit: 50 });
});

test('the span tree: order, orphans, a cycle, a long chain', () => {
  const s = (spanId, parentSpanId, startedAt) => ({ spanId, parentSpanId, startedAt, endedAt: startedAt + 1 });
  const rows = v.spanTree([s('a', null, 0), s('b', 'a', 1), s('c', 'b', 2), s('d', 'a', 3), s('x', 'missing', 4), s('p', 'q', 5), s('q', 'p', 6)]);
  assert.deepEqual(rows.map(r => `${r.span.spanId}${r.depth}`), ['a0', 'b1', 'c2', 'd1', 'x0', 'p0', 'q1']);
  const chain = Array.from({ length: 100_000 }, (_, i) => s(`n${i}`, i ? `n${i - 1}` : null, i));
  const deep = v.spanTree(chain);
  assert.equal(deep.length, 100_000);
  assert.equal(deep.at(-1).depth, 99_999);
  assert.deepEqual(v.bar({ startedAt: 50, endedAt: 75 }, 0, 100), { left: 50, width: 25 });
  assert.deepEqual(v.bar({ startedAt: 90, endedAt: null }, 0, 100), { left: 90, width: 10 });
  assert.deepEqual(v.bar({ startedAt: -10, endedAt: 500 }, 0, 100), { left: 0, width: 100 });
  assert.equal(v.traceEnd([s('a', null, 0), { spanId: 'b', startedAt: 7, endedAt: null }]), 7);
});

test('a load that fails is not kept: after a 401, the key is given and the next call loads', async () => {
  let calls = 0, authorized = false;
  const models = v.cached(async () => {
    calls++;
    if (!authorized) throw new Error('401: an API key is required');
    return ['made-up-large'];
  });
  await models.get().catch(() => {});
  authorized = true; // the key is given
  assert.deepEqual(await models.get(), ['made-up-large']);
  assert.deepEqual(await models.get(), ['made-up-large']);
  assert.equal(calls, 2, 'a value that loaded is kept');
  models.reset(); // another key: load again
  assert.deepEqual(await models.get(), ['made-up-large']);
  assert.equal(calls, 3);
});

test('formats', () => {
  assert.equal(v.nanos(0), '—');
  assert.equal(v.nanos(12_345_678), '$0.0123');
  assert.equal(v.nanos(2_500_000_000), '$2.50');
  assert.equal(v.dollars(0.00001), '<$0.0001');
  assert.equal(v.ms(850), '850 ms');
  assert.equal(v.ms(1500), '1.50 s');
  assert.equal(v.ms(125_000), '2m 5s');
  assert.equal(v.duration(1, null), 'running');
  assert.equal(v.bytes(999), '999 B');
  assert.equal(v.bytes(1_234_567), '1.2 MB');
  assert.equal(v.int(1234567), '1,234,567');
  assert.equal(v.line('a\n  b', 10), 'a b');
  assert.equal(v.line('x'.repeat(20), 10), 'xxxxxxxxx…');
});

test('a long text is cut, and the button shows it all', () => {
  const long = 'y'.repeat(v.SHOW_CHARS + 5);
  const block = v.textBlock(doc, 'Input', long, () => {});
  const pre = elements(block).find(e => e.tagName === 'PRE');
  assert.equal(pre.textContent.length, v.SHOW_CHARS);
  const more = elements(block).find(e => e.tagName === 'BUTTON' && e.textContent.startsWith('Show all'));
  more.listeners.click[0]({ currentTarget: more });
  assert.equal(pre.textContent, long);
  // The copy button copies the whole text, not the part on the page.
  let copied;
  const block2 = v.textBlock(doc, 'Output', long, t => (copied = t));
  elements(block2).find(e => e.tagName === 'BUTTON' && e.textContent === 'Copy').listeners.click[0]({ currentTarget: null });
  assert.equal(copied, long);
});
