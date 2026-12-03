// The viewer's pages: the router, the calls to the JSON query API, and the forms. The nodes come from view.mjs, where
// every value from the API becomes text. Read-only: the viewer calls no route that writes.
import * as v from './view.mjs';

const doc = document;
const el = (...a) => v.el(doc, ...a);
const $ = id => doc.getElementById(id);
const main = $('main');

// ---- the API ----

/** sessionStorage only: the key is gone when the tab closes, and it is never put in a URL. */
const KEY = 'magpie.apiKey';

class ApiError extends Error {
  constructor(status, message) {
    super(message);
    this.status = status;
  }
}

async function api(path, body) {
  const headers = { accept: 'application/json' };
  const key = sessionStorage.getItem(KEY);
  if (key) headers.authorization = `Bearer ${key}`;
  if (body !== undefined) headers['content-type'] = 'application/json';
  const res = await fetch(path, {
    method: body === undefined ? 'GET' : 'POST',
    headers,
    body: body === undefined ? undefined : JSON.stringify(body),
    credentials: 'omit',
    cache: 'no-store',
  });
  const data = await res.json().catch(() => null);
  if (res.status === 401) {
    if (key) sessionStorage.removeItem(KEY);
    askKey(key ? 'The server did not take this key.' : '');
  }
  if (!res.ok) throw new ApiError(res.status, data?.error ?? `${res.status} ${res.statusText}`);
  return data;
}

const enc = encodeURIComponent;

// ---- the API key (only with `--auth keys`) ----

function askKey(message) {
  const dialog = $('key-dialog');
  $('key-error').textContent = message;
  keyButton();
  if (!dialog.open) dialog.showModal();
}

$('key-form').addEventListener('submit', e => {
  e.preventDefault();
  const key = $('key-input').value.trim();
  // A header value: visible ASCII only. Anything else would make fetch throw.
  if (!/^[\x21-\x7e]+$/.test(key)) {
    $('key-error').textContent = 'A key is one word of visible ASCII characters (mgp_ and 64 hex characters).';
    return;
  }
  sessionStorage.setItem(KEY, key);
  $('key-input').value = '';
  $('key-dialog').close();
  keyButton();
  storePanel();
  route();
});

function keyButton() {
  const b = $('key-button');
  const has = !!sessionStorage.getItem(KEY);
  b.hidden = false;
  b.textContent = has ? 'Forget key' : 'API key';
  b.onclick = () => {
    if (has) {
      sessionStorage.removeItem(KEY);
      keyButton();
      location.reload();
    } else askKey('');
  };
}
if (sessionStorage.getItem(KEY)) keyButton();

// ---- the store panel ----

async function storePanel() {
  try {
    const s = await api('/v1/storage');
    const mode = s.mode && s.mode !== 'local' ? el('span', { class: 'chip' }, s.mode) : '';
    $('store').replaceChildren(
      el('span', { title: 'spans in this store' }, el('b', null, v.int(s.spans)), ' spans'),
      el('span', { title: 'traces in this store' }, el('b', null, v.int(s.traces)), ' traces'),
      el('span', { title: 'bytes of the store files on disk' }, el('b', null, v.bytes(s.diskBytes)), ' on disk'),
      mode);
  } catch {
    $('store').replaceChildren();
  }
}

// ---- small parts ----

async function copy(text, button) {
  const was = button.textContent;
  try {
    await navigator.clipboard.writeText(text);
    button.textContent = 'Copied';
  } catch {
    button.textContent = 'Copy failed';
  }
  setTimeout(() => (button.textContent = was), 1200);
}

const problem = e => el('p', { class: 'problem' }, e instanceof ApiError ? `${e.status}: ${e.message}` : String(e?.message ?? e));
const loading = () => el('p', { class: 'muted loading' }, 'Loading…');

function nav(which) {
  for (const [id, name] of [['nav-traces', 'traces'], ['nav-sessions', 'sessions']]) $(id).classList.toggle('active', which === name);
}

/** A select of time ranges, and two inputs for a custom range. */
function rangeFields(f, onChange) {
  const custom = f.range === 'custom';
  const from = el('input', { type: 'datetime-local', name: 'from', value: f.from || undefined, hidden: !custom, 'aria-label': 'from' });
  const to = el('input', { type: 'datetime-local', name: 'to', value: f.to || undefined, hidden: !custom, 'aria-label': 'to' });
  const select = el('select', { name: 'range', 'aria-label': 'time range', on: { change: e => {
    const c = e.target.value === 'custom';
    from.hidden = to.hidden = !c;
    if (!c) onChange();
  } } },
  ...[['all', 'Any time'], ['15m', 'Last 15 minutes'], ['1h', 'Last hour'], ['24h', 'Last 24 hours'], ['7d', 'Last 7 days'], ['30d', 'Last 30 days'], ['custom', 'From … to …']]
    .map(([value, label]) => el('option', { value, selected: (f.range || 'all') === value }, label)));
  return [select, from, to];
}

const formValues = form => Object.fromEntries([...new FormData(form)].filter(([, x]) => x !== ''));

/** Pages through a list with cursors: `load(cursor)` gives `{rows, count, nextCursor}`. */
function pager(box, load, gen) {
  const stack = []; // the cursors of the pages before this one (null: page 1)
  const go = async cursor => {
    box.replaceChildren(loading());
    try {
      const page = await load(cursor);
      if (gen !== generation) return;
      const prev = el('button', { type: 'button', class: 'ghost', disabled: stack.length === 0, on: { click: () => go(stack.pop()) } }, '← Newer');
      const next = el('button', { type: 'button', class: 'ghost', disabled: !page.nextCursor, on: { click: () => { stack.push(cursor); go(page.nextCursor); } } }, 'Older →');
      const one = !stack.length && !page.nextCursor;
      box.replaceChildren(page.body, one ? '' : el('div', { class: 'pager' }, prev, el('span', { class: 'muted' }, `page ${stack.length + 1}`), next));
    } catch (e) {
      if (gen === generation) box.replaceChildren(problem(e));
    }
  };
  go(null);
}

// ---- traces: search and list ----

let models = null;

async function modelList() {
  if (models) return models;
  try {
    const { rows } = await api('/v1/aggregate', { groupBy: { field: 'model' } });
    models = rows.map(r => r.key).filter(k => typeof k === 'string');
  } catch {
    models = [];
  }
  return models;
}

/** Fills the model cell of each trace row from the trace's spans, 4 requests at a time. */
async function fillModels(rows, gen) {
  let i = 0;
  const work = async () => {
    while (i < rows.length && gen === generation) {
      const row = rows[i++];
      const cell = row.querySelector('.model');
      try {
        const { spans } = await api(`/v1/traces/${enc(row.dataset.trace)}/spans?limit=500`);
        cell.textContent = [...new Set(spans.map(s => s.model).filter(Boolean))].join(', ') || v.dash;
      } catch {
        cell.textContent = v.dash;
      }
    }
  };
  await Promise.all([work(), work(), work(), work()]);
}

function tracesPage(params, gen) {
  nav('traces');
  const f = Object.fromEntries(params);
  const form = el('form', { class: 'search', role: 'search', on: { submit: e => {
    e.preventDefault();
    const next = '#/?' + new URLSearchParams(formValues(form));
    if (location.hash === next) route(); else location.hash = next;
  } } },
  el('div', { class: 'search-line' },
    el('select', { name: 'mode', 'aria-label': 'search mode', title: 'Words: every word; "a phrase in quotes". Phrase: the words next to each other. Contains: a piece of a word, as LIKE %...%.' },
      ...[['words', 'Words'], ['phrase', 'Phrase'], ['contains', 'Contains']].map(([value, label]) => el('option', { value, selected: (f.mode || 'words') === value }, label))),
    el('input', { type: 'search', name: 'q', value: f.q, placeholder: 'Search prompts and answers: refund policy, "exact phrase"', 'aria-label': 'search text', autocomplete: 'off', spellcheck: 'false' }),
    el('button', { type: 'submit' }, 'Search')),
  el('div', { class: 'filters' },
    ...rangeFields(f, () => form.requestSubmit()),
    el('input', { name: 'model', value: f.model, placeholder: 'model', list: 'models', 'aria-label': 'model', autocomplete: 'off' }),
    el('datalist', { id: 'models' }),
    el('input', { name: 'user', value: f.user, placeholder: 'user id', 'aria-label': 'user id', autocomplete: 'off' }),
    el('input', { name: 'session', value: f.session, placeholder: 'session id', 'aria-label': 'session id', autocomplete: 'off' }),
    el('label', { class: 'check' }, el('input', { type: 'checkbox', name: 'errors', value: '1', checked: f.errors === '1' }), 'Errors only')));
  const status = el('p', { class: 'status muted', 'aria-live': 'polite' });
  const list = el('div', { class: 'list' });
  main.replaceChildren(form, status, list);
  modelList().then(ms => form.querySelector('#models')?.replaceChildren(...ms.map(m => el('option', { value: m }))));

  const query = v.traceQuery(f);
  const searched = Object.keys(f).some(k => k !== 'mode' && k !== 'range') || (f.range && f.range !== 'all');
  pager(list, async cursor => {
    const t = performance.now();
    const page = await api('/v1/traces/find', { ...query, cursor });
    const took = performance.now() - t;
    if (gen === generation) {
      status.replaceChildren(el('b', null, v.int(page.count)), ` trace${page.count === 1 ? '' : 's'}`,
        el('span', { title: 'from the request to the answer, measured in this browser' }, ` · answered in ${v.ms(took)}`));
    }
    if (page.count === 0 && !searched) return { body: empty(), nextCursor: null };
    const rows = page.traces.map(tr => v.traceRow(doc, tr));
    fillModels(rows, gen);
    return { body: el('div', { class: 'table' }, v.traceHead(doc), rows.length ? rows : el('p', { class: 'muted pad' }, 'No trace matches.')), nextCursor: page.nextCursor };
  }, gen);
}

/** What to show on a store with no traces: how to send some. */
function empty() {
  const origin = location.origin;
  return el('div', { class: 'empty' },
    el('h2', null, 'No traces yet'),
    el('p', null, 'Point any OpenTelemetry SDK at this server:'),
    el('pre', { class: 'text' }, `OTEL_EXPORTER_OTLP_ENDPOINT=${origin}\nOTEL_EXPORTER_OTLP_PROTOCOL=http/protobuf`),
    el('p', { class: 'muted' }, 'Or import old traces: magpie-server import --dir <store> --format magpie|otlp|langsmith <file>. New spans show up about 0.5 s after they arrive.'));
}

// ---- one trace ----

/** The trace on the page now, so a click on a span does not load the tree again. */
let shown = null;

const SPAN_PAGE = 2000;

async function tracePage(traceId, spanId, gen) {
  nav('traces');
  if (shown?.traceId === traceId && main.contains(shown.node)) return selectSpan(spanId ?? shown.rootSpanId, gen);
  main.replaceChildren(loading());
  try {
    const [found, list, scored] = await Promise.all([
      api('/v1/traces/find', { filter: { traceId }, limit: 1, previewChars: 0 }),
      api(`/v1/traces/${enc(traceId)}/spans?limit=${SPAN_PAGE}`),
      api(`/v1/traces/${enc(traceId)}/scores`),
    ]);
    if (gen !== generation) return;
    const t = found.traces[0];
    if (!t && list.count === 0) {
      main.replaceChildren(el('p', { class: 'problem' }, 'No trace with this id.'));
      return;
    }
    const tree = el('div', { class: 'tree', role: 'list' });
    const detail = el('div', { class: 'detail-box' });
    shown = { traceId, spans: list.spans, count: list.count, cursor: list.nextCursor, scores: scored.scores, tree, detail, rootSpanId: t?.rootSpanId ?? list.spans[0]?.spanId };
    const traceScores = scored.scores.filter(s => !s.spanId);
    shown.node = el('div', { class: 'trace' },
      el('header', { class: 'trace-head' },
        el('div', null, el('a', { href: '#/', class: 'muted' }, '← Traces'),
          el('h1', null, t?.name || '(no name)', t?.errorCount ? el('span', { class: 'badge bad' }, `${t.errorCount} failed`) : '')),
        v.facts(doc, [
          ['Trace', el('span', { class: 'mono' }, traceId, ' ', el('button', { type: 'button', class: 'ghost small', on: { click: e => copy(traceId, e.currentTarget) } }, 'Copy'))],
          ['Started', t && v.time(t.startedAt)],
          ['Duration', t && v.duration(t.startedAt, t.endedAt)],
          ['Spans', v.int(list.count)],
          ['Tokens', t && `${v.int(t.inputTokens)} in · ${v.int(t.outputTokens)} out`],
          ['Cost', t && v.nanos(t.costNanos)],
          ['First token', t?.timeToFirstTokenMs === undefined ? null : v.ms(t.timeToFirstTokenMs)],
          ['User', t?.userId],
          ['Session', t?.sessionId ? el('a', { href: `#/session/${enc(t.sessionId)}`, class: 'mono' }, t.sessionId) : null],
        ]),
        traceScores.length ? el('section', { class: 'block' }, el('header', null, el('h3', null, 'Scores of this trace')), v.scoreTable(doc, traceScores)) : ''),
      el('div', { class: 'split' }, el('div', { class: 'tree-box' }, tree), detail));
    main.replaceChildren(shown.node);
    drawTree();
    selectSpan(spanId ?? shown.rootSpanId, gen);
  } catch (e) {
    if (gen === generation) main.replaceChildren(problem(e));
  }
}

function drawTree() {
  const s = shown;
  const t0 = s.spans.reduce((m, x) => Math.min(m, x.startedAt), Infinity);
  const rows = v.treeRows(doc, s.traceId, v.spanTree(s.spans), t0, v.traceEnd(s.spans), s.selected);
  const more = s.cursor
    ? el('button', { type: 'button', class: 'ghost', on: { click: async e => {
      e.currentTarget.disabled = true;
      try {
        const page = await api(`/v1/traces/${enc(s.traceId)}/spans?limit=${SPAN_PAGE}&cursor=${enc(s.cursor)}`);
        s.spans = s.spans.concat(page.spans);
        s.cursor = page.nextCursor;
        drawTree();
      } catch (err) {
        s.tree.append(problem(err));
      }
    } } }, `Show ${v.int(Math.min(SPAN_PAGE, s.count - s.spans.length))} more of ${v.int(s.count)} spans`)
    : '';
  s.tree.replaceChildren(...rows, more);
}

async function selectSpan(spanId, gen) {
  const s = shown;
  if (!spanId) return s.detail.replaceChildren(el('p', { class: 'muted' }, 'This trace has no spans.'));
  s.selected = spanId;
  for (const row of s.tree.querySelectorAll('.span-row')) row.classList.toggle('selected', row.dataset.span === spanId);
  s.detail.replaceChildren(loading());
  try {
    const span = await api(`/v1/traces/${enc(s.traceId)}/spans/${enc(spanId)}`);
    if (gen !== generation) return;
    s.detail.replaceChildren(v.spanDetail(doc, span, s.scores.filter(x => x.spanId === spanId), copy));
  } catch (e) {
    if (gen === generation) s.detail.replaceChildren(problem(e));
  }
}

// ---- sessions ----

function sessionsPage(params, gen) {
  nav('sessions');
  const f = Object.fromEntries(params);
  const form = el('form', { class: 'search', on: { submit: e => {
    e.preventDefault();
    const next = '#/sessions?' + new URLSearchParams(formValues(form));
    if (location.hash === next) route(); else location.hash = next;
  } } },
  el('div', { class: 'filters' },
    el('input', { name: 'user', value: f.user, placeholder: 'user id', 'aria-label': 'user id', autocomplete: 'off' }),
    ...rangeFields(f, () => form.requestSubmit()),
    el('button', { type: 'submit' }, 'Find sessions')));
  const status = el('p', { class: 'status muted' });
  const list = el('div', { class: 'list' });
  main.replaceChildren(form, status, list);
  const query = v.sessionQuery(f);
  pager(list, async cursor => {
    const page = await api('/v1/sessions/find', { ...query, cursor });
    if (gen === generation) status.replaceChildren(el('b', null, v.int(page.count)), ` session${page.count === 1 ? '' : 's'}, newest first`);
    const rows = page.sessions.map(s => v.sessionRow(doc, s));
    const body = rows.length
      ? el('div', { class: 'table' }, v.sessionHead(doc), rows)
      : el('p', { class: 'muted pad' }, 'No sessions. A trace is in a session when a span has session.id (OpenTelemetry) or sessionId.');
    return { body, nextCursor: page.nextCursor };
  }, gen);
}

/** The most traces of a session drawn at once. */
const SESSION_ROWS = 500;

async function sessionPage(sessionId, gen) {
  nav('sessions');
  main.replaceChildren(loading());
  try {
    // ponytail: GET /v1/sessions/:id returns every trace of the session; page /v1/traces/find with
    // filter.sessionId if sessions of many thousands of traces become normal.
    const [{ session: s, traces }, { scores }] = await Promise.all([api(`/v1/sessions/${enc(sessionId)}`), api(`/v1/sessions/${enc(sessionId)}/scores`)]);
    if (gen !== generation) return;
    const rows = traces.slice(0, SESSION_ROWS).map(t => v.traceRow(doc, t));
    main.replaceChildren(el('div', { class: 'session' },
      el('header', { class: 'trace-head' },
        el('div', null, el('a', { href: '#/sessions', class: 'muted' }, '← Sessions'), el('h1', { class: 'mono' }, s.sessionId)),
        v.facts(doc, [
          ['User', s.userId],
          ['Started', v.time(s.startedAt)],
          ['Duration', v.duration(s.startedAt, s.endedAt)],
          ['Traces', v.int(s.traceCount)],
          ['Spans', v.int(s.spanCount)],
          ['Failed spans', s.errorCount ? v.int(s.errorCount) : null],
          ['Tokens', `${v.int(s.inputTokens)} in · ${v.int(s.outputTokens)} out`],
          ['Cost', v.nanos(s.costNanos)],
        ]),
        el('section', { class: 'block' }, el('header', null, el('h3', null, 'Scores of this session')), v.scoreTable(doc, scores))),
      el('p', { class: 'status muted' }, `Traces, oldest first${traces.length > SESSION_ROWS ? ` (the first ${v.int(SESSION_ROWS)} of ${v.int(traces.length)})` : ''}`),
      el('div', { class: 'table' }, v.traceHead(doc), rows)));
    fillModels(rows, gen);
  } catch (e) {
    if (gen === generation) main.replaceChildren(problem(e));
  }
}

// ---- the router: #/ (traces), #/trace/<id>[/<span id>], #/sessions, #/session/<id> ----

let generation = 0;

function route() {
  const gen = ++generation;
  const hash = location.hash.replace(/^#/, '') || '/';
  const [path, query = ''] = hash.split('?');
  const parts = path.split('/').filter(Boolean).map(p => {
    try {
      return decodeURIComponent(p);
    } catch {
      return p;
    }
  });
  const params = new URLSearchParams(query);
  if (parts[0] === 'trace' && parts[1]) return tracePage(parts[1], parts[2], gen);
  shown = null;
  if (parts[0] === 'sessions') return sessionsPage(params, gen);
  if (parts[0] === 'session' && parts[1]) return sessionPage(parts[1], gen);
  return tracesPage(params, gen);
}

window.addEventListener('hashchange', route);
storePanel();
setInterval(() => doc.visibilityState === 'visible' && storePanel(), 15000);
route();
