// The parts of the viewer that build queries and turn API answers into page nodes. No fetch, no global state:
// every function that makes nodes takes the `document` to make them with, so `test/view.test.mjs` runs them in Node.
//
// SECURITY: every value from the API goes into the page as TEXT. Nodes are made only with `createElement` and
// `createTextNode` (`el` below). No `innerHTML`, no attribute that runs code (`on...`, `style`, `src`), and no link
// that is not a `#` route of this page. The test checks it with spans that hold HTML, and checks that no file of the
// viewer uses an HTML parser of the DOM.

/** Attributes `el` may set (besides `aria-*` and `data-*`). Nothing here can run code or load a URL. */
const ATTRS = new Set(['class', 'title', 'href', 'id', 'role', 'type', 'name', 'value', 'placeholder', 'for', 'tabindex',
  'autocomplete', 'spellcheck', 'disabled', 'checked', 'selected', 'list', 'hidden']);

/**
 * A new element. `props`: attributes (see ATTRS), `on: {click: fn}` for events, `style: {left: '3%'}` for CSS
 * properties set through the CSSOM (allowed by the CSP, unlike a style attribute). `kids`: nodes, or values that become
 * text nodes; null, undefined and false are skipped; arrays are flattened.
 */
export function el(doc, tag, props, ...kids) {
  const node = doc.createElement(tag);
  for (const [k, v] of Object.entries(props ?? {})) {
    if (v === undefined || v === null || v === false) continue;
    if (k === 'on') {
      for (const [event, fn] of Object.entries(v)) node.addEventListener(event, fn);
    } else if (k === 'style') {
      for (const [p, x] of Object.entries(v)) node.style[p] = String(x);
    } else {
      if (!ATTRS.has(k) && !k.startsWith('aria-') && !k.startsWith('data-')) throw new Error(`attribute not allowed: ${k}`);
      if (k === 'href' && !String(v).startsWith('#')) throw new Error('a link must be a # route of this page');
      node.setAttribute(k, v === true ? '' : String(v));
    }
  }
  append(doc, node, kids);
  return node;
}

function append(doc, node, kids) {
  for (const k of kids) {
    if (k === null || k === undefined || k === false) continue;
    if (Array.isArray(k)) append(doc, node, k);
    else if (typeof k === 'object') node.appendChild(k); // a node (a plain object throws: never shown as HTML)
    else node.appendChild(doc.createTextNode(String(k)));
  }
}

// ---- a value loaded once ----

/** `get()` loads the value at its first call and keeps it. A load that fails is not kept (a 401 before the key is
 * given): the next `get()` loads again. `reset()` forgets the value (a new key can be of another store). */
export function cached(load) {
  let value = null; // a promise
  return {
    get() {
      return (value ??= load().catch(e => {
        value = null;
        throw e;
      }));
    },
    reset() {
      value = null;
    },
  };
}

// ---- formats ----

export const dash = '—';

export function int(n) {
  return n === null || n === undefined ? dash : Number(n).toLocaleString('en-US');
}

/** US dollars. */
export function dollars(d) {
  if (d === null || d === undefined) return dash;
  if (d === 0) return '$0';
  if (d < 0.0001) return '<$0.0001';
  return '$' + (d >= 1 ? d.toFixed(2) : d.toFixed(4));
}

export function nanos(n) {
  return n ? dollars(n / 1e9) : dash;
}

export function ms(n) {
  if (n === null || n === undefined || Number.isNaN(n)) return dash;
  if (n < 1000) return `${Math.round(n)} ms`;
  if (n < 60000) return `${(n / 1000).toFixed(2)} s`;
  const m = Math.floor(n / 60000);
  return m < 60 ? `${m}m ${Math.round((n % 60000) / 1000)}s` : `${Math.floor(m / 60)}h ${m % 60}m`;
}

export function bytes(b) {
  if (b === null || b === undefined) return dash;
  const units = ['B', 'KB', 'MB', 'GB', 'TB'];
  let i = 0;
  while (b >= 1000 && i < units.length - 1) (b /= 1000), i++;
  return `${i ? b.toFixed(1) : b} ${units[i]}`;
}

const pad = (n, w = 2) => String(n).padStart(w, '0');

/** Local time, `2026-12-03 14:05:09`. */
export function time(t) {
  if (t === null || t === undefined) return dash;
  const d = new Date(t);
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}`;
}

export function duration(from, to) {
  return to === null || to === undefined ? 'running' : ms(to - from);
}

/** The first line of a text, cut to `n` characters. */
export function line(text, n = 160) {
  const s = String(text ?? '').replace(/\s+/g, ' ').trim();
  return s.length > n ? s.slice(0, n - 1) + '…' : s;
}

// ---- queries (the JSON shapes of crates/server/README.md, "Query API") ----

export const RANGES = { '15m': 15 * 60e3, '1h': 3600e3, '24h': 86400e3, '7d': 7 * 86400e3, '30d': 30 * 86400e3 };

/**
 * The text conditions of a search box. Mode `words` (default): every word; a part in double quotes is a phrase.
 * `phrase`: the whole text is one phrase. `contains`: a piece of a word, as `LIKE '%...%'`.
 */
export function texts(q, mode = 'words') {
  q = String(q ?? '').trim();
  if (!q) return [];
  if (mode === 'contains') return [{ contains: q }];
  if (mode === 'phrase') return [{ phrase: q.replace(/^"(.*)"$/s, '$1') }];
  const out = [];
  const rest = q.replace(/"([^"]*)"/g, (_, p) => {
    if (p.trim()) out.push({ phrase: p.trim() });
    return ' ';
  }).replace(/\s+/g, ' ').trim();
  if (rest) out.unshift({ words: rest });
  return out;
}

/** `{from, to}` in ms for a range name (`RANGES`), or `custom` with `datetime-local` values. */
export function timeRange(f, now = Date.now()) {
  if (f.range === 'custom') {
    const at = v => (v ? new Date(v).getTime() : NaN);
    const [from, to] = [at(f.from), at(f.to)];
    return { from: Number.isFinite(from) ? from : undefined, to: Number.isFinite(to) ? to : undefined };
  }
  return RANGES[f.range] ? { from: now - RANGES[f.range] } : {};
}

/** The body of `POST /v1/traces/find` for the search form `f`. */
export function traceQuery(f, now = Date.now()) {
  const filter = { ...timeRange(f, now) };
  if (f.errors) filter.hasError = true;
  if (f.user?.trim()) filter.userId = f.user.trim();
  if (f.session?.trim()) filter.sessionId = f.session.trim();
  const anySpan = [];
  const t = texts(f.q, f.mode);
  if (t.length === 1) anySpan.push({ text: t[0] });
  if (t.length > 1) anySpan.push({ and: t.map(text => ({ text })) }); // every part, in one span
  if (f.model?.trim()) anySpan.push({ model: f.model.trim() });
  const q = { filter, limit: 50, previewChars: 200 };
  if (anySpan.length) q.anySpan = anySpan;
  return q;
}

/** The body of `POST /v1/sessions/find` for the form `f`. */
export function sessionQuery(f, now = Date.now()) {
  const filter = { ...timeRange(f, now) };
  if (f.user?.trim()) filter.userId = f.user.trim();
  return { filter, limit: 50 };
}

// ---- the span tree ----

/** The spans of a trace (light spans, oldest first) as rows `{span, depth}` in tree order. A span whose parent is not
 * in the list is a root. Never loops: a cycle of parents is shown too, each span once. */
export function spanTree(spans) {
  const ids = new Set(spans.map(s => s.spanId));
  const kids = new Map();
  const roots = [];
  for (const s of spans) {
    const p = s.parentSpanId;
    if (p && p !== s.spanId && ids.has(p)) (kids.get(p) ?? kids.set(p, []).get(p)).push(s);
    else roots.push(s);
  }
  const out = [];
  const seen = new Set();
  const walk = root => {
    const stack = [[root, 0]]; // no recursion: a chain of 100,000 spans is fine
    while (stack.length) {
      const [s, depth] = stack.pop();
      if (seen.has(s.spanId)) continue;
      seen.add(s.spanId);
      out.push({ span: s, depth });
      const c = kids.get(s.spanId) ?? [];
      for (let i = c.length - 1; i >= 0; i--) stack.push([c[i], depth + 1]);
    }
  };
  roots.forEach(walk);
  spans.forEach(walk); // spans in a cycle of parents
  return out;
}

/** Where the bar of a span sits on the timeline of a trace from t0 to t1, in percent. */
export function bar(span, t0, t1) {
  const total = Math.max(1, t1 - t0);
  const left = Math.min(100, Math.max(0, ((span.startedAt - t0) / total) * 100));
  const end = span.endedAt ?? t1;
  const width = Math.min(100 - left, Math.max(0, ((end - span.startedAt) / total) * 100));
  return { left, width };
}

export function traceEnd(spans) {
  return spans.reduce((m, s) => Math.max(m, s.endedAt ?? s.startedAt), -Infinity);
}

// ---- page parts ----

const errorMark = (doc, n) => (n ? el(doc, 'span', { class: 'err', title: `${n} failed span${n > 1 ? 's' : ''}` }, '●', n > 1 ? ` ${n}` : '') : '');

/** One row of a trace list. Returns the row; its model cell has the class `model` (filled later by the page). */
export function traceRow(doc, t) {
  const input = line(t.inputPreview), output = line(t.outputPreview);
  return el(doc, 'a', { class: 'row trace-row', href: `#/trace/${encodeURIComponent(t.traceId)}`, 'data-trace': t.traceId },
    el(doc, 'span', { class: 'c-time', title: time(t.startedAt) }, time(t.startedAt)),
    el(doc, 'span', { class: 'c-main' },
      el(doc, 'span', { class: 'name' }, t.name || '(no name)', errorMark(doc, t.errorCount)),
      input || output ? el(doc, 'span', { class: 'preview' },
        input ? el(doc, 'span', { class: 'in' }, input) : '',
        output ? el(doc, 'span', { class: 'out' }, output) : '') : ''),
    el(doc, 'span', { class: 'c-model model' }, ''),
    el(doc, 'span', { class: 'c-num', title: `${int(t.inputTokens)} in, ${int(t.outputTokens)} out` }, int(t.inputTokens + t.outputTokens)),
    el(doc, 'span', { class: 'c-num' }, nanos(t.costNanos)),
    el(doc, 'span', { class: 'c-num' }, duration(t.startedAt, t.endedAt)),
    el(doc, 'span', { class: 'c-num' }, int(t.spanCount)));
}

export function traceHead(doc) {
  return el(doc, 'div', { class: 'row head trace-row', role: 'presentation' },
    ...['Started', 'Trace', 'Model', 'Tokens', 'Cost', 'Duration', 'Spans'].map((h, i) => el(doc, 'span', { class: i > 2 ? 'c-num' : '' }, h)));
}

export function sessionRow(doc, s) {
  return el(doc, 'a', { class: 'row session-row', href: `#/session/${encodeURIComponent(s.sessionId)}` },
    el(doc, 'span', { class: 'c-time' }, time(s.startedAt)),
    el(doc, 'span', { class: 'c-main' },
      el(doc, 'span', { class: 'name mono' }, s.sessionId, errorMark(doc, s.errorCount)),
      el(doc, 'span', { class: 'preview' },
        s.firstInput ? el(doc, 'span', { class: 'in' }, line(s.firstInput)) : '',
        s.lastOutput ? el(doc, 'span', { class: 'out' }, line(s.lastOutput)) : '')),
    el(doc, 'span', { class: 'c-model mono' }, s.userId ?? dash),
    el(doc, 'span', { class: 'c-num' }, int(s.traceCount)),
    el(doc, 'span', { class: 'c-num' }, int(s.inputTokens + s.outputTokens)),
    el(doc, 'span', { class: 'c-num' }, nanos(s.costNanos)),
    el(doc, 'span', { class: 'c-num' }, duration(s.startedAt, s.endedAt)));
}

export function sessionHead(doc) {
  return el(doc, 'div', { class: 'row head session-row', role: 'presentation' },
    ...['Started', 'Session', 'User', 'Traces', 'Tokens', 'Cost', 'Duration'].map((h, i) => el(doc, 'span', { class: i > 2 ? 'c-num' : '' }, h)));
}

/** The rows of the span tree, each a link to the span, with its bar on the timeline. */
export function treeRows(doc, traceId, rows, t0, t1, selected) {
  return rows.map(({ span: s, depth }) => {
    const b = bar(s, t0, t1);
    return el(doc, 'a', {
      class: 'span-row' + (s.spanId === selected ? ' selected' : '') + (s.hasError ? ' failed' : ''),
      href: `#/trace/${encodeURIComponent(traceId)}/${encodeURIComponent(s.spanId)}`,
      'data-span': s.spanId,
    },
    el(doc, 'span', { class: 'label', style: { paddingLeft: `${Math.min(depth, 40) * 14 + 6}px` } },
      el(doc, 'span', { class: `kind k-${kindClass(s.kind)}` }, s.kind || 'span'),
      el(doc, 'span', { class: 'name' }, s.name || '(no name)'),
      s.model && !String(s.name).includes(s.model) ? el(doc, 'span', { class: 'model' }, s.model) : '',
      s.hasError ? el(doc, 'span', { class: 'err', title: 'failed' }, '●') : ''),
    el(doc, 'span', { class: 'track' }, el(doc, 'span', { class: `bar k-${kindClass(s.kind)}`, style: { left: `${b.left}%`, width: `max(2px, ${b.width}%)` } })),
    el(doc, 'span', { class: 'dur' }, duration(s.startedAt, s.endedAt)));
  });
}

/** A CSS class part for a span kind: only letters, digits and `-`. */
export function kindClass(kind) {
  return ['agent_run', 'model_generation', 'tool_call'].includes(kind) ? kind.replace(/_/g, '-') : 'other';
}

/** A list of label / value pairs; pairs with no value are left out. */
export function facts(doc, pairs) {
  return el(doc, 'dl', { class: 'facts' },
    pairs.filter(([, v]) => v !== null && v !== undefined && v !== '' && v !== dash)
      .map(([k, v]) => el(doc, 'div', null, el(doc, 'dt', null, k), el(doc, 'dd', null, v))));
}

/** The longest text put into the page at once; the rest comes with a button. */
export const SHOW_CHARS = 100_000;

/** A text block: pre-wrapped, with a copy button, and a "show all" button for a long text. */
export function textBlock(doc, title, text, copy) {
  text = String(text ?? '');
  const pre = el(doc, 'pre', { class: 'text' }, text.length > SHOW_CHARS ? text.slice(0, SHOW_CHARS) : text);
  const more = text.length > SHOW_CHARS
    ? el(doc, 'button', { type: 'button', class: 'ghost', on: { click: e => { pre.textContent = text; e.currentTarget.remove(); } } },
      `Show all ${int(text.length)} characters`)
    : '';
  return el(doc, 'section', { class: 'block' },
    el(doc, 'header', null, el(doc, 'h3', null, title, el(doc, 'span', { class: 'muted' }, ` ${int(text.length)} chars`)),
      el(doc, 'button', { type: 'button', class: 'ghost', on: { click: e => copy(text, e.currentTarget) } }, 'Copy')),
    text ? pre : el(doc, 'p', { class: 'muted' }, 'empty'), more);
}

export function json(value) {
  return JSON.stringify(value, null, 2);
}

export function scoreTable(doc, scores) {
  if (!scores?.length) return el(doc, 'p', { class: 'muted' }, 'No scores.');
  return el(doc, 'table', { class: 'scores' },
    el(doc, 'thead', null, el(doc, 'tr', null, ...['Name', 'Value', 'Label', 'Source', 'On', 'Comment'].map(h => el(doc, 'th', null, h)))),
    el(doc, 'tbody', null, ...scores.map(s => el(doc, 'tr', null,
      el(doc, 'td', null, s.name),
      el(doc, 'td', { class: 'num' }, s.type === 'category' ? dash : String(s.value)),
      el(doc, 'td', null, s.label ?? ''),
      el(doc, 'td', null, s.source ?? ''),
      el(doc, 'td', { class: 'mono' }, s.spanId ? `span ${s.spanId}` : s.sessionId && !s.traceId ? 'session' : 'trace'),
      el(doc, 'td', null, s.comment ?? '')))));
}

/** The detail of one span: every field, the full input and output, attributes, events, and its scores. */
export function spanDetail(doc, s, scores, copy) {
  const tokens = s.inputTokens || s.outputTokens ? `${int(s.inputTokens)} in · ${int(s.outputTokens)} out` : null;
  const parts = [s.cacheReadTokens && `${int(s.cacheReadTokens)} cache read`, s.cacheWriteTokens && `${int(s.cacheWriteTokens)} cache write`,
    s.reasoningTokens && `${int(s.reasoningTokens)} reasoning`].filter(Boolean).join(' · ');
  const events = Array.isArray(s.events) ? s.events : s.events ? [s.events] : [];
  return el(doc, 'div', { class: 'detail' },
    el(doc, 'header', { class: 'detail-head' },
      el(doc, 'span', { class: `kind k-${kindClass(s.kind)}` }, s.kind || 'span'),
      el(doc, 'h2', null, s.name || '(no name)'),
      s.status === 'error' || s.error ? el(doc, 'span', { class: 'badge bad' }, 'error') : s.status === 'ok' ? el(doc, 'span', { class: 'badge ok' }, 'ok') : ''),
    s.error ? el(doc, 'pre', { class: 'error-text' }, s.error) : '',
    facts(doc, [
      ['Span', el(doc, 'span', { class: 'mono' }, s.spanId)],
      ['Parent', s.parentSpanId ? el(doc, 'span', { class: 'mono' }, s.parentSpanId) : null],
      ['Model', s.model],
      ['Started', time(s.startedAt)],
      ['Duration', duration(s.startedAt, s.endedAt)],
      ['Tokens', tokens],
      ['Token parts', parts || null],
      ['First token', s.timeToFirstTokenMs === undefined ? null : ms(s.timeToFirstTokenMs)],
      ['Cost', s.cost === null || s.cost === undefined ? null : dollars(s.cost) + (s.costComputed ? ' (computed)' : '')],
      ['User', s.userId],
      ['Session', s.sessionId ? el(doc, 'a', { href: `#/session/${encodeURIComponent(s.sessionId)}`, class: 'mono' }, s.sessionId) : null],
      ['Service', s.service],
      ['Environment', s.environment],
      ['Tags', s.tags?.length ? s.tags.join(', ') : null],
    ]),
    textBlock(doc, 'Input', s.input, copy),
    textBlock(doc, 'Output', s.output, copy),
    s.attributes ? textBlock(doc, 'Attributes', json(s.attributes), copy) : '',
    events.length ? el(doc, 'section', { class: 'block' }, el(doc, 'header', null, el(doc, 'h3', null, `Events (${events.length})`)),
      ...events.map(e => el(doc, 'div', { class: 'event' },
        el(doc, 'div', null, el(doc, 'strong', null, e?.name ?? 'event'), e?.time ? el(doc, 'span', { class: 'muted' }, ` ${time(e.time)}`) : ''),
        e?.attributes ? el(doc, 'pre', { class: 'text small' }, json(e.attributes)) : ''))) : '',
    el(doc, 'section', { class: 'block' }, el(doc, 'header', null, el(doc, 'h3', null, 'Scores of this span')), scoreTable(doc, scores)));
}
